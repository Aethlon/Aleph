import { useState, useEffect, useCallback } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  StackIcon as ServerStack01Icon,
  PlusIcon as Add01Icon,
  ArrowClockwiseIcon as RefreshIcon,
  TrashIcon as Delete02Icon,
  MagnifyingGlassIcon as Search01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  XIcon as Cancel01Icon,
  DownloadSimpleIcon as Download04Icon,
  InfoIcon as InformationCircleIcon,
  WarningCircleIcon as AlertCircleIcon,
} from '@phosphor-icons/react';
import { Section, GhostInput, F, easeSnappy, errorText as errText, ghostButtonStyle, chipStyle } from '../../../packages/settings/shared';
import { Loader } from '../../../packages/motion/primitives/Loader';
import LspAutoInstallSetting from '../../lsp/LspAutoInstallSetting';
import { lastFailureFor, useLspStore } from '../../../lib/lsp/lspStore';
import { useStore } from '../../../store';
import {
  saveCustomLspServer,
  removeCustomLspServer,
  setLspEnabled,
  checkLspBinary,
  lspInstallRecipes,
  lspInstallServer,
  lspInstallPrivate,
  lspDoctor,
  subscribeLspInstallProgress,
  type LspServerInfo,
  type LspBinaryCheck,
  type LspInstallRecipe,
} from '../../../lib/api/lspAdmin';
import { resolveLspBinary } from '../../../lib/lsp/installRuntime';
import { npmSourceFor } from '../../../lib/lsp/autoInstall';

interface LspForm {
  name: string;
  languageId: string;
  command: string;
  args: string;
  extensions: string;
  enabled: boolean;
}

const emptyForm: LspForm = { name: '', languageId: '', command: '', args: '', extensions: '', enabled: true };

const INSTALL_BANNER_KEY = 'haru.lsp.installBanner.dismissed';

interface InstallState {
  running: boolean;
  lastMessage: string | null;
}

function truncate(text: string, max: number): string {
  const clean = text.replace(/\s+/g, ' ').trim();
  return clean.length > max ? clean.slice(0, max - 1) + '…' : clean;
}

interface BinaryCheckState {
  checking: boolean;
  result: LspBinaryCheck | null;
  error: string | null;
  /** Resolved from HARU's managed/private tree rather than the user's PATH. */
  managed?: boolean;
}

function ToggleSwitch({ on, onChange, disabled }: { on: boolean; onChange: () => void; disabled?: boolean }) {
  return (
    <button
      onClick={onChange}
      disabled={disabled}
      aria-pressed={on}
      style={{
        width: 34, height: 20, borderRadius: 'var(--radius-pill)', border: 'none',
        cursor: disabled ? 'default' : 'pointer', padding: 2,
        display: 'flex', alignItems: 'center', justifyContent: 'flex-start',
        background: on ? 'var(--success)' : 'var(--bg-active)',
        opacity: disabled ? 0.5 : 1,
        transition: 'background 0.2s cubic-bezier(0.16,1,0.3,1)',
      }}
    >
      <motion.span
        animate={{ x: on ? 14 : 0 }}
        transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
        style={{ width: 16, height: 16, borderRadius: 'var(--radius-circle)', background: 'var(--bg-base)' }}
      />
    </button>
  );
}

/**
 * Full-panel failure state, mirroring GitPanel's `ErrorCard`. Used when the
 * server list itself could not be read: the list is then empty for a reason
 * the user cannot infer, so the only honest states are "here is why" and
 * "try again" — never a bare "no servers registered".
 */
function ErrorCard({ title, detail, actionLabel, busy, onRetry }: {
  title: string; detail: string; actionLabel: string; busy?: boolean; onRetry: () => void;
}) {
  return (
    <div style={{
      display: 'flex', alignItems: 'center', justifyContent: 'center',
      padding: '24px 0', fontFamily: F.sans,
    }}>
      <div style={{
        maxWidth: 380, width: '100%', display: 'flex', flexDirection: 'column', gap: 10,
        padding: 16, borderRadius: 10,
        border: '1px solid color-mix(in srgb, var(--error) 35%, transparent)',
        background: 'color-mix(in srgb, var(--error) 7%, transparent)',
      }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <PhosphorIcon icon={AlertCircleIcon} size={16} strokeWidth={1.5} color="var(--error)" style={{ flexShrink: 0 }} />
          <span style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)' }}>{title}</span>
        </div>
        <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', lineHeight: 1.55, wordBreak: 'break-word' }}>
          {detail}
        </span>
        <button onClick={onRetry} disabled={busy} style={{
          ...ghostButtonStyle(), justifyContent: 'center',
          borderColor: 'color-mix(in srgb, var(--error) 35%, transparent)',
          background: 'color-mix(in srgb, var(--error) 12%, transparent)',
          color: busy ? 'var(--text-dim)' : 'var(--error)',
          cursor: busy ? 'default' : 'pointer', opacity: busy ? 0.6 : 1,
        }}>
          {busy ? <Loader size={3} /> : <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.5} color="currentColor" />}
          {actionLabel}
        </button>
      </div>
    </div>
  );
}

export default function LanguageServersTab() {
  // The list comes from `lspStore`, which loads it once at init and re-reads it
  // whenever a failure is recorded. It used to be local `useState` fetched by
  // this panel alone, which is precisely why the footer chip and the language
  // servers window could not show a recorded failure for a language nobody had
  // opened a file of: they had no way to see the rows Settings was reading.
  //
  // One reader, one fetch. `refreshServers` collapses concurrent reads, so
  // mounting this panel while init is still loading is one request rather than
  // two, and the Refresh button below is a deliberate re-read rather than the
  // only one that ever happens.
  const servers = useLspStore((s) => s.servers);
  const serversLoaded = useLspStore((s) => s.serversLoaded);
  const privateNpm = useLspStore((s) => s.privateNpm);
  const refreshServers = useLspStore((s) => s.refreshServers);
  const setServerEnabledLocally = useLspStore((s) => s.setServerEnabledLocally);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Kept apart from `error`: a failed list read means we know nothing about
  // the servers, so the whole panel is untrustworthy and gets an ErrorCard,
  // whereas a failed toggle/remove only invalidates that one server.
  const [listError, setListError] = useState<string | null>(null);
  const [binaryChecks, setBinaryChecks] = useState<Record<string, BinaryCheckState>>({});
  const [formOpen, setFormOpen] = useState(false);
  const [form, setForm] = useState<LspForm>(emptyForm);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [recipes, setRecipes] = useState<Record<string, LspInstallRecipe>>({});
  const [installs, setInstalls] = useState<Record<string, InstallState>>({});
  const [manualOpenFor, setManualOpenFor] = useState<string | null>(null);
  const [bannerDismissed, setBannerDismissed] = useState(() => {
    try {
      return localStorage.getItem(INSTALL_BANNER_KEY) === '1';
    } catch {
      return false;
    }
  });
  const addNotification = useStore((s) => s.addNotification);
  const [doctorBusy, setDoctorBusy] = useState(false);

  const copyDiagnostics = useCallback(async () => {
    setDoctorBusy(true);
    try {
      const report = await lspDoctor();
      await navigator.clipboard.writeText(JSON.stringify(report, null, 2));
      addNotification('Language-server diagnostics copied to the clipboard.', 'success');
    } catch (e: unknown) {
      addNotification(`Could not collect diagnostics — ${errText(e)}`, 'error');
    } finally {
      setDoctorBusy(false);
    }
  }, [addNotification]);

  useEffect(() => {
    let alive = true;
    lspInstallRecipes()
      .then((rs) => {
        if (alive) setRecipes(Object.fromEntries(rs.map((r) => [r.id, r])));
      })
      .catch((e: unknown) => {
        // Recipes only power the "Install"/"Manual install guide" affordances,
        // so the list is still usable - but say so instead of failing silently.
        addNotification(`Could not load install recipes — ${errText(e)}`, 'error');
      });
    const unsub = subscribeLspInstallProgress((p) => {
      setInstalls((prev) => ({
        ...prev,
        [p.id]: { running: prev[p.id]?.running ?? false, lastMessage: p.message },
      }));
    });
    return () => {
      alive = false;
      unsub.then((fn) => fn());
    };
  }, [addNotification]);

  /**
   * Re-read the shared list, and own the two states this panel adds on top of it.
   *
   * `refreshServers` never rejects — the store keeps the previous rows and records
   * the reason — so the failure is read back out of the store afterwards rather
   * than caught here. That is the difference that matters for Settings: a failed
   * re-read must not blank a list that was on screen a moment ago, and the
   * ErrorCard has to say the list is *untrustworthy* rather than empty.
   */
  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    await refreshServers();
    const failed = useLspStore.getState().serversError;
    setListError(failed);
    setLoading(false);
    if (failed) addNotification(`Could not load language servers — ${failed}`, 'error');
  }, [addNotification, refreshServers]);

  useEffect(() => {
    // A re-read on mount, not only when there is nothing to show: the store's own
    // list is shared with two other surfaces, and Settings is where the user goes
    // precisely when they doubt what those two said. `refreshServers` folds a
    // concurrent init read into the request already in flight, so this is not a
    // second fetch.
    void load();
  }, [load]);

  const handleToggle = async (s: LspServerInfo, enabled: boolean) => {
    setError(null);
    // Optimistic, and rolled back below. The write is local to the store: the
    // authoritative flag only exists once `lsp_set_enabled` returns, and the next
    // `refreshServers` replaces it either way.
    setServerEnabledLocally(s.name, enabled);
    try {
      await setLspEnabled(s.name, enabled);
    } catch (e: unknown) {
      setServerEnabledLocally(s.name, s.enabled);
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  const handleCheck = async (s: LspServerInfo) => {
    setBinaryChecks((prev) => ({ ...prev, [s.name]: { checking: true, result: null, error: null } }));
    try {
      const result = await checkLspBinary(s.command);
      if (result.found) {
        setBinaryChecks((prev) => ({ ...prev, [s.name]: { checking: false, result, error: null } }));
        return;
      }
      // Not being on PATH is the *expected* state for a server HARU installed
      // into its own tree (private npm under ~/.haru/lsp/npm, or a managed
      // download). Ask the same resolver the start path uses rather than
      // concluding "not installed" from PATH alone — that conclusion is what
      // used to leave a working private install with an Install button next to
      // it. `false`: checking must not download anything as a side effect.
      const resolved = await resolveLspBinary(s.language_id, false);
      setBinaryChecks((prev) => ({
        ...prev,
        [s.name]: {
          checking: false,
          result: resolved.path ? { found: true, path: resolved.path } : result,
          error: null,
          managed: Boolean(resolved.path),
        },
      }));
    } catch (e: unknown) {
      setBinaryChecks((prev) => ({
        ...prev,
        [s.name]: { checking: false, result: null, error: e instanceof Error ? e.message : String(e) },
      }));
    }
  };

  const handleInstall = async (s: LspServerInfo) => {
    const recipe = recipes[s.language_id];
    if (!recipe || installs[s.language_id]?.running) return;
    setInstalls((prev) => ({ ...prev, [s.language_id]: { running: true, lastMessage: 'starting…' } }));
    try {
      // A language with a private recipe belongs in HARU's prefix, not the
      // user's global one. This is the same installer the automatic path uses,
      // and the only one that writes the managed record a later start resolves.
      const privateSource = npmSourceFor(privateNpm, s.language_id);
      if (privateSource) {
        await lspInstallPrivate(s.language_id);
      } else {
        await lspInstallServer(s.language_id);
      }
      await handleCheck(s);
      addNotification(
        privateSource
          ? `${recipe.label} language server installed into Aleph's own directory`
          : `${recipe.label} language server installed`,
        'success',
      );
      setInstalls((prev) => ({ ...prev, [s.language_id]: { running: false, lastMessage: 'installed' } }));
    } catch (e: unknown) {
      // No toast here. `lspStore` folds `lsp-install-progress` and reports a
      // failure once, classified, with the install log behind it — and this
      // panel's own generic toast would land right next to that one for every
      // server that fails. The reason is still on screen: `lastMessage` is
      // rendered under the row, which is where the user clicked.
      const message = e instanceof Error ? e.message : String(e);
      setInstalls((prev) => ({ ...prev, [s.language_id]: { running: false, lastMessage: truncate(message, 120) } }));
    }
  };

  const dismissBanner = () => {
    setBannerDismissed(true);
    try {
      localStorage.setItem(INSTALL_BANNER_KEY, '1');
    } catch {
      /* storage unavailable */
    }
  };

  const handleRemove = async (name: string) => {
    setError(null);
    try {
      await removeCustomLspServer(name);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
    await load();
  };

  const handleSave = async () => {
    if (!form.name.trim() || !form.languageId.trim() || !form.command.trim()) {
      setSaveError('name, language id and command are required');
      return;
    }
    setSaving(true);
    setSaveError(null);
    const args = form.args.split(',').map((a) => a.trim()).filter(Boolean);
    const fileExtensions = form.extensions.split(',').map((a) => a.trim()).filter(Boolean);
    try {
      await saveCustomLspServer({
        name: form.name.trim(),
        language_id: form.languageId.trim(),
        command: form.command.trim(),
        args,
        file_extensions: fileExtensions,
        enabled: form.enabled,
      });
      setFormOpen(false);
      setForm(emptyForm);
      await load();
    } catch (e: unknown) {
      setSaveError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  const runningCount = servers.filter((s) => s.running).length;
  // `running: false` is not the same as broken — a language with no server
  // configured for it, or one nobody has opened a file of, is simply idle. Only a
  // recorded failure says the server is *failing*, and that is what this counts.
  const failedCount = servers.filter((s) => !s.running && lastFailureFor(servers, s.language_id)).length;
  /**
   * "Asked, and the answer has not arrived."
   *
   * The list is shared now, so this panel can mount while the store's own read at
   * init is still in flight. Rendering "No language servers registered." in that
   * window would state as a fact something that is merely unknown yet — the same
   * mistake `explainMissingServer`'s `not-checked` exists to avoid. `serversLoaded`
   * is what distinguishes the two, and it flips on a failed read too, which is
   * when the ErrorCard below takes over instead.
   */
  const unasked = loading || !serversLoaded;

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 32, color: 'var(--text-main)', fontFamily: F.sans }}>
      {/* The automatic-install control belongs above the server list: it decides
          whether a missing server is fetched or offered, so it is a precondition
          for reading the list rather than another thing in it. */}
      <LspAutoInstallSetting />
      {!bannerDismissed && (
        <div style={{
          display: 'flex', alignItems: 'center', gap: 10, padding: '8px 12px', borderRadius: 'var(--radius-input)',
          background: 'color-mix(in srgb, var(--info) 8%, transparent)',
          border: '1px solid color-mix(in srgb, var(--info) 25%, transparent)',
          color: 'var(--text-muted)', fontSize: 'var(--font-xs)',
        }}>
          <PhosphorIcon icon={InformationCircleIcon} size={13} strokeWidth={1.5} color="var(--info)" />
          <span style={{ flex: 1 }}>Missing language servers can be installed automatically.</span>
          <button
            onClick={dismissBanner}
            aria-label="Dismiss"
            style={{ background: 'none', border: 'none', cursor: 'pointer', padding: 2, display: 'flex', color: 'var(--text-dim)' }}
            onMouseEnter={(e) => { e.currentTarget.style.color = 'var(--text-main)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.color = 'var(--text-dim)'; }}
          >
            <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={1.5} color="currentColor" />
          </button>
        </div>
      )}
      <Section title="Language Servers">
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', marginBottom: 12, gap: 12 }}>
          <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', fontFamily: F.sans, display: 'flex', alignItems: 'center', gap: 8 }}>
            {unasked ? (
              <Loader />
            ) : (
              `${servers.length} server${servers.length === 1 ? '' : 's'} · ${runningCount} running`
              + // Only when something is actually failing: a permanent "0 failed"
                // on a healthy install is noise, and it trains the eye to skip the
                // count that matters.
                (failedCount > 0 ? ` · ${failedCount} failed` : '')
            )}
          </div>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <button
              onClick={() => void copyDiagnostics()}
              disabled={doctorBusy}
              title="Copy PATH, Node, managed servers and toolchain state for a bug report"
              style={{ ...ghostButtonStyle(), opacity: doctorBusy ? 0.6 : 1 }}
              onMouseEnter={(e) => { e.currentTarget.style.borderColor = 'var(--accent)'; e.currentTarget.style.color = 'var(--accent)'; }}
              onMouseLeave={(e) => { e.currentTarget.style.borderColor = 'var(--border)'; e.currentTarget.style.color = 'var(--text-main)'; }}
            >
              <PhosphorIcon icon={InformationCircleIcon} size={14} strokeWidth={1.5} color="currentColor" />
              {doctorBusy ? 'Copying…' : 'Copy diagnostics'}
            </button>
            <button
              onClick={load}
              disabled={loading}
              style={{ ...ghostButtonStyle(), opacity: loading ? 0.6 : 1 }}
              onMouseEnter={(e) => { e.currentTarget.style.borderColor = 'var(--accent)'; e.currentTarget.style.color = 'var(--accent)'; }}
              onMouseLeave={(e) => { e.currentTarget.style.borderColor = 'var(--border)'; e.currentTarget.style.color = 'var(--text-main)'; }}
            >
              <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.5} color="currentColor" />
              Refresh
            </button>
          </div>
        </div>

        {error && (
          <div style={{
            padding: '10px 14px', borderRadius: '6px', fontSize: 'var(--font-xs)', marginBottom: 10,
            background: 'color-mix(in srgb, var(--error) 8%, transparent)',
            border: '1px solid color-mix(in srgb, var(--error) 25%, transparent)',
            color: 'var(--error)',
          }}>
            {error}
          </div>
        )}

        {listError ? (
          <ErrorCard
            title="Language servers unavailable"
            detail={`The server list could not be read: ${listError}`}
            actionLabel={loading ? 'Retrying…' : 'Retry'}
            busy={loading}
            onRetry={() => { setListError(null); void load(); }}
          />
        ) : (
          <>
            {!unasked && servers.length === 0 && (
              <div style={{ color: 'var(--text-muted)', fontSize: 'var(--font-sm)', fontFamily: F.sans }}>
                No language servers registered.
              </div>
            )}

            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              {servers.map((s) => {
                const check = binaryChecks[s.name];
                const recipe = s.builtin ? recipes[s.language_id] : undefined;
                const install = installs[s.language_id];
                // Why the last start failed, if it did. A server that is running
                // now is not reported as broken whatever happened to a previous
                // process — the failure belongs to that process, and the backend
                // already cleared it when this one came up.
                const failure = s.running ? null : lastFailureFor(servers, s.language_id);
                const state = s.running ? 'running' : failure ? 'failed' : 'idle';
                return (
                  <div
                    key={s.name}
                    data-testid="lsp-server-row"
                    data-language={s.language_id}
                    data-state={state}
                    style={{
                      display: 'flex', alignItems: 'flex-start', gap: 12,
                      padding: '12px 14px', borderRadius: 10,
                      background: 'var(--bg-base)', boxShadow: 'var(--dock-ring)',
                    }}
                  >
                    <div style={{
                      width: 32, height: 32, borderRadius: 'var(--radius-input)', flexShrink: 0,
                      background: 'var(--bg-card)', border: '1px solid var(--border)',
                      display: 'flex', alignItems: 'center', justifyContent: 'center', color: 'var(--accent)',
                    }}>
                      <PhosphorIcon icon={ServerStack01Icon} size={15} strokeWidth={1.5} color="currentColor" />
                    </div>

                    <div style={{ flex: 1, minWidth: 0 }}>
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                        <span style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)', fontFamily: F.mono }}>{s.name}</span>
                        {/* Three origins, not two: a server contributed by an
                            extension is neither HARU's nor something the user
                            typed into lsp.json, and calling it "custom" leaves
                            the row's own Remove button implying the user could
                            delete it. `source` names the origin and
                            `extension_id` names the owner. */}
                        {s.source === 'builtin' ? (
                          <span style={chipStyle('color-mix(in srgb, var(--info) 14%, transparent)', 'var(--info)')}>BUILTIN</span>
                        ) : s.source === 'extension' ? (
                          <span
                            style={chipStyle('color-mix(in srgb, var(--accent) 14%, transparent)', 'var(--accent)')}
                            title={`Contributed by the extension ${s.extension_id ?? ''} — disable that extension in Settings > Extensions`}
                          >
                            EXTENSION
                          </span>
                        ) : s.source === 'project' ? (
                          <span
                            style={chipStyle('color-mix(in srgb, var(--accent) 14%, transparent)', 'var(--accent)')}
                            title="Defined in this project's .haru/lsp.json"
                          >
                            PROJECT
                          </span>
                        ) : (
                          <span style={chipStyle('color-mix(in srgb, var(--accent) 14%, transparent)', 'var(--accent)')}>CUSTOM</span>
                        )}
                        {s.source === 'extension' && s.extension_id && (
                          <span style={{ fontSize: 'var(--font-3xs)', fontFamily: F.mono, color: 'var(--text-dim)' }}>
                            {s.extension_id}
                          </span>
                        )}
                        <span style={{ width: 8, height: 8, borderRadius: 'var(--radius-circle)', background: s.running ? 'var(--success)' : failure ? 'var(--error)' : 'var(--text-faint)' }} />
                        <span style={{ fontSize: 'var(--font-3xs)', fontFamily: F.mono, color: failure ? 'var(--error)' : 'var(--text-dim)' }}>
                          {state}
                        </span>
                      </div>
                      <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap', marginTop: 4 }}>
                        {s.file_extensions.map((ext) => (
                          <span key={ext} style={{
                            fontSize: 'var(--font-3xs)', fontFamily: F.mono, padding: '1px 7px', borderRadius: 'var(--radius-pill)',
                            background: 'var(--bg-active)', color: 'var(--text-muted)', letterSpacing: '0.03em',
                          }}>
                            {ext}
                          </span>
                        ))}
                      </div>
                      <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-dim)', fontFamily: F.mono, marginTop: 4 }}>
                        {[s.command, ...s.args].join(' ')}
                      </div>
                      {/* The reason, on the row, unmissable. This is the sentence
                          the user came for: whether the binary is missing, the
                          proxy died before answering `initialize`, or the server
                          crashed with its output attached. Verbatim, and
                          whitespace-preserving because the backend appends the
                          server's own stderr, which has line breaks of its own.
                          The check below can say the binary is absent, but only
                          this says why the start actually failed. */}
                      {failure && (
                        <div
                          data-testid="lsp-server-failure"
                          title={failure.at ? `Last failure: ${new Date(failure.at).toLocaleString()}` : 'Last failure'}
                          style={{
                            marginTop: 4, fontSize: 'var(--font-2xs)', fontFamily: F.mono,
                            color: 'var(--error)', lineHeight: 1.5,
                            whiteSpace: 'pre-wrap', wordBreak: 'break-word',
                          }}
                        >
                          {failure.message}
                        </div>
                      )}
                      <div style={{ fontSize: 'var(--font-xs)', marginTop: 4, display: 'flex', alignItems: 'center', gap: 6, minHeight: 16 }}>
                        {check?.checking ? (
                          <span style={{ display: 'flex', alignItems: 'center', gap: 6, color: 'var(--text-dim)' }}>
                            <Loader size={3} /> checking binary
                          </span>
                        ) : check?.result ? (
                          check.result.found ? (
                            <span style={{ display: 'flex', alignItems: 'center', gap: 6, color: 'var(--success)' }}>
                              <PhosphorIcon icon={CheckmarkCircle01Icon} size={12} strokeWidth={1.5} color="currentColor" />
                              <span style={{ fontFamily: F.mono, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                                {check.managed ? 'Aleph-managed: ' : ''}
                                {check.result.path || 'found'}
                              </span>
                            </span>
                          ) : (
                            <span style={{ color: 'var(--error)' }}>binary not found on path</span>
                          )
                        ) : check?.error ? (
                          <span style={{ color: 'var(--error)' }}>{check.error}</span>
                        ) : null}
                      </div>
                      {install?.lastMessage != null && (
                        <div style={{
                          display: 'flex', alignItems: 'center', gap: 6, marginTop: 2, minHeight: 16,
                          fontSize: 'var(--font-2xs)', fontFamily: F.mono,
                          color: install.running ? 'var(--accent)' : install.lastMessage === 'installed' ? 'var(--success)' : 'var(--text-dim)',
                        }}>
                          {install.running && <Loader size={3} />}
                          <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                            {truncate(install.lastMessage, 110)}
                          </span>
                        </div>
                      )}
                      {recipe?.manager === 'manual' && check?.result && !check.result.found && recipe.manualInstructions && (
                        <div style={{ marginTop: 6 }}>
                          <button
                            onClick={() => setManualOpenFor((v) => (v === s.name ? null : s.name))}
                            style={{ ...ghostButtonStyle(), border: 'none', background: 'none', padding: '4px 0', fontSize: 'var(--font-xs)' }}
                            onMouseEnter={(e) => { e.currentTarget.style.color = 'var(--accent)'; }}
                            onMouseLeave={(e) => { e.currentTarget.style.color = 'var(--text-main)'; }}
                          >
                            <PhosphorIcon icon={InformationCircleIcon} size={12} strokeWidth={1.5} color="currentColor" />
                            Manual install guide
                          </button>
                          {manualOpenFor === s.name && (
                            <pre style={{
                              whiteSpace: 'pre-wrap', margin: '6px 0 0', padding: '10px 12px',
                              borderRadius: '6px', fontSize: 'var(--font-2xs)', fontFamily: F.mono, lineHeight: 1.5,
                              color: 'var(--text-muted)',
                              background: 'var(--bg-card)', border: '1px solid var(--border)',
                            }}>
                              {recipe.manualInstructions}
                            </pre>
                          )}
                        </div>
                      )}
                    </div>

                    <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexShrink: 0, paddingTop: 2 }}>
                      {recipe && recipe.manager !== 'manual' && check?.result && !check.result.found && (
                        <button
                          onClick={() => handleInstall(s)}
                          disabled={install?.running}
                          style={{ ...ghostButtonStyle(), border: 'none', background: 'none', color: install?.running ? 'var(--accent)' : 'var(--text-main)', padding: '6px 10px', opacity: install?.running ? 0.7 : 1 }}
                          onMouseEnter={(e) => { if (!install?.running) e.currentTarget.style.color = 'var(--accent)'; }}
                          onMouseLeave={(e) => { e.currentTarget.style.color = install?.running ? 'var(--accent)' : 'var(--text-main)'; }}
                        >
                          {install?.running ? (
                            <Loader size={3} />
                          ) : (
                            <>
                              <PhosphorIcon icon={Download04Icon} size={13} strokeWidth={1.5} color="currentColor" />
                              Install
                            </>
                          )}
                        </button>
                      )}
                      <button
                        onClick={() => handleCheck(s)}
                        disabled={check?.checking}
                        style={{ ...ghostButtonStyle(), border: 'none', background: 'none', color: 'var(--text-dim)', padding: '6px 10px', opacity: check?.checking ? 0.5 : 1 }}
                        onMouseEnter={(e) => { e.currentTarget.style.color = 'var(--text-muted)'; }}
                        onMouseLeave={(e) => { e.currentTarget.style.color = 'var(--text-dim)'; }}
                      >
                        <PhosphorIcon icon={Search01Icon} size={13} strokeWidth={1.5} color="currentColor" />
                        Check
                      </button>
                      {/* An extension's server has no entry of its own to flip —
                          the backend would answer "ok" and change nothing — so
                          the control is withheld rather than shown broken. The
                          extension's own switch in Settings > Extensions is the
                          one that persists. */}
                      {s.source === 'extension' ? (
                        <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans, maxWidth: 180, lineHeight: 1.45 }}>
                          On/off with the extension in Settings → Extensions
                        </span>
                      ) : s.source === 'project' ? (
                        <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans, maxWidth: 180, lineHeight: 1.45 }}>
                          Edit <code>.haru/lsp.json</code> in the project root to change this
                        </span>
                      ) : (
                        <ToggleSwitch on={s.enabled} onChange={() => handleToggle(s, !s.enabled)} />
                      )}
                      {s.source === 'user' && (
                        <button
                          onClick={() => handleRemove(s.name)}
                          style={{ ...ghostButtonStyle(), border: 'none', background: 'none', color: 'var(--text-dim)', padding: '6px 10px' }}
                          onMouseEnter={(e) => { e.currentTarget.style.color = 'var(--error)'; }}
                          onMouseLeave={(e) => { e.currentTarget.style.color = 'var(--text-dim)'; }}
                        >
                          <PhosphorIcon icon={Delete02Icon} size={13} strokeWidth={1.5} color="currentColor" />
                          Remove
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          </>
        )}
      </Section>

      <Section title="Add Custom Language Server">
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', marginBottom: 12 }}>
          <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', fontFamily: F.sans }}>
            Register a stdio LSP server and attach it to a language id.
          </div>
          <button
            onClick={() => setFormOpen((v) => !v)}
            style={ghostButtonStyle()}
            onMouseEnter={(e) => { e.currentTarget.style.borderColor = 'var(--accent)'; e.currentTarget.style.color = 'var(--accent)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.borderColor = 'var(--border)'; e.currentTarget.style.color = 'var(--text-main)'; }}
          >
            <PhosphorIcon icon={Add01Icon} size={14} strokeWidth={1.5} color="currentColor" />
            Add server
          </button>
        </div>

        <AnimatePresence>
          {formOpen && (
            <motion.div
              initial={{ height: 0, opacity: 0 }}
              animate={{ height: 'auto', opacity: 1 }}
              exit={{ height: 0, opacity: 0 }}
              transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
              style={{ overflow: 'hidden' }}
            >
              <div style={{
                display: 'flex', flexDirection: 'column', gap: 16,
                padding: '16px 18px 18px', borderRadius: 10,
                background: 'var(--bg-base)', boxShadow: 'var(--dock-ring)',
              }}>
                <GhostInput label="name" value={form.name} onChange={(v) => setForm((f) => ({ ...f, name: v }))} placeholder="My Language Server" />
                <GhostInput label="language id" value={form.languageId} onChange={(v) => setForm((f) => ({ ...f, languageId: v }))} placeholder="mylang" />
                <GhostInput label="command" value={form.command} onChange={(v) => setForm((f) => ({ ...f, command: v }))} placeholder="my-lsp-binary" />
                <GhostInput label="args" value={form.args} onChange={(v) => setForm((f) => ({ ...f, args: v }))} placeholder="--stdio" />
                <GhostInput label="extensions" value={form.extensions} onChange={(v) => setForm((f) => ({ ...f, extensions: v }))} placeholder="myext, myext2" />

                <button
                  type="button"
                  aria-pressed={form.enabled}
                  onClick={() => setForm((f) => ({ ...f, enabled: !f.enabled }))}
                  style={{
                    alignSelf: 'flex-start', display: 'flex', alignItems: 'center', gap: 8,
                    background: 'none', border: 'none', cursor: 'pointer', padding: 0,
                  }}
                >
                  <span style={{
                    width: 16, height: 16, borderRadius: 4, flexShrink: 0,
                    border: `1px solid ${form.enabled ? 'var(--accent)' : 'var(--border-strong)'}`,
                    background: form.enabled ? 'var(--accent)' : 'transparent',
                    display: 'flex', alignItems: 'center', justifyContent: 'center',
                    transition: 'all 0.15s',
                  }}>
                    {form.enabled && <PhosphorIcon icon={CheckmarkCircle01Icon} size={12} strokeWidth={1.5} color="var(--bg-base)" />}
                  </span>
                  <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', fontFamily: F.sans }}>enabled</span>
                </button>

                {saveError && (
                  <div style={{
                    padding: '8px 12px', borderRadius: '6px', fontSize: 'var(--font-xs)',
                    background: 'color-mix(in srgb, var(--error) 8%, transparent)',
                    border: '1px solid color-mix(in srgb, var(--error) 25%, transparent)',
                    color: 'var(--error)',
                  }}>
                    {saveError}
                  </div>
                )}

                <div style={{ display: 'flex', alignItems: 'center', gap: 8, justifyContent: 'flex-end' }}>
                  <button
                    onClick={() => { setFormOpen(false); setForm(emptyForm); setSaveError(null); }}
                    style={{ ...ghostButtonStyle(), border: 'none', background: 'none', color: 'var(--text-dim)' }}
                  >
                    Cancel
                  </button>
                  <motion.button
                    onClick={handleSave}
                    disabled={saving}
                    whileHover={{ scale: saving ? 1 : 1.015 }}
                    whileTap={{ scale: saving ? 1 : 0.985 }}
                    transition={easeSnappy}
                    style={{
                      padding: '8px 20px', borderRadius: 'var(--radius-input)', border: 'none',
                      background: 'var(--text-main)', color: 'var(--bg-base)',
                      fontSize: 'var(--font-xs)', fontFamily: F.sans, fontWeight: 400,
                      cursor: saving ? 'default' : 'pointer', opacity: saving ? 0.6 : 1,
                      display: 'flex', alignItems: 'center', gap: 6,
                    }}
                  >
                    {saving ? <Loader /> : 'Save server'}
                  </motion.button>
                </div>
              </div>
            </motion.div>
          )}
        </AnimatePresence>
      </Section>

      {/* No catalogue is named here. The section above is the catalogue, read
          straight from the backend's config table, and a hand-kept prose copy of
          it drifts: this paragraph still read "JSON, HTML, CSS, Markdown,
          ESLint and PowerShell alongside…" and named neither yaml nor the newly
          configured toml, so it contradicted the list ten lines above it. */}
      <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-dim)', fontFamily: F.sans, display: 'flex', flexDirection: 'column', gap: 6, marginTop: -16 }}>
        <span>
          None of these servers is bundled with Aleph — each one still has to be installed, and the list
          above is what says whether it is. Custom servers run over stdio and must speak LSP.
        </span>
        <span>Changed files are hot-reloaded into language servers so agent and editor diagnostics stay in sync.</span>
      </div>
    </div>
  );
}
