import { useCallback, useEffect, useRef, useState } from 'react';
import { AnimatePresence, motion, useReducedMotion } from 'framer-motion';
import { openUrl } from '@tauri-apps/plugin-opener';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ArrowClockwiseIcon as RefreshIcon,
  ArrowLeftIcon as ArrowLeft01Icon,
  ArrowRightIcon as ArrowRight01Icon,
  ArrowUpRightIcon as ArrowUpRight01Icon,
  CheckIcon as Check01Icon,
  WarningIcon as Warning01Icon,
} from '@phosphor-icons/react';
import { Modal } from '../../packages/ui/primitives/Modal';
import ProviderAccountCard from '../../components/settings/ProviderAccountCard';
import { ProviderMark } from '../../components/settings/ProviderMark';
import type { DiscoveredProviderSource, ProviderInfo } from '../../lib/api/providers';
import { providerDiscoverExisting, providerImportExisting } from '../../lib/api/providers';
import {
  FIRST_RUN_PROVIDERS,
  firstRunProvider,
  firstRunProviderLabel,
  firstRunProviderStatus,
  hasBlockedProvider,
  preferredFirstRunProvider,
  usableProviderRow,
} from './firstRunProvider';
import './first-run-provider.css';

const EASE = [0.16, 1, 0.3, 1] as const;
/** Shared duration for every SETUP ⇄ READY move (the style guide's ≤ 240ms). */
const MOTION_SECONDS = 0.22;

export interface FirstRunProviderSetupProps {
  providers: readonly ProviderInfo[];
  loading?: boolean;
  loadFailed?: boolean;
  onConnected: () => void;
  onSkip: () => void;
  onContinue: () => void;
  onRetry: () => void;
  onOpenSettings: () => void;
  /** Cross-project lesson sharing; off unless the person opts in. */
  sharing?: boolean;
  onSharingChange?: (enabled: boolean) => void;
  /** Rendered inside the stepped onboarding wizard instead of as its own screen. */
  embedded?: boolean;
  onBack?: () => void;
  continueLabel?: string;
}

/** Short, honest tile copy. The full status stays in the dialog. */
function tileAction(kind: string, loading: boolean): string {
  if (loading) return 'Checking';
  switch (kind) {
    case 'available':
      return 'Ready';
    case 'models_unavailable':
      return 'Plan limited';
    case 'invalid_credential':
      return 'Key rejected';
    case 'network_unavailable':
      return 'Unavailable';
    default:
      return 'Connect';
  }
}

function toneForKind(kind: string): string {
  if (kind === 'available') return 'success';
  if (kind === 'invalid_credential') return 'danger';
  if (kind === 'models_unavailable' || kind === 'network_unavailable') return 'warning';
  return 'neutral';
}

function TileGlyph({ kind, loading }: { kind: string; loading: boolean }) {
  if (loading) return null;
  if (kind === 'available') {
    return <PhosphorIcon icon={Check01Icon} size={12} strokeWidth={1.9} color="currentColor" />;
  }
  if (kind !== 'not_connected') {
    return <PhosphorIcon icon={Warning01Icon} size={12} strokeWidth={1.9} color="currentColor" />;
  }
  return <PhosphorIcon icon={ArrowRight01Icon} size={12} strokeWidth={1.8} color="currentColor" />;
}

/**
 * First-run provider screen.
 *
 * Two states share one band: SETUP (pick a provider, optionally import one
 * already on this computer) and READY (a usable provider exists). READY is
 * entered either because the screen opened with a usable provider or because
 * an import/connection just succeeded; it names the provider, quiets the tile
 * grid and hands focus to Continue. The dialog is an overlay on top of either
 * state, never a third state.
 */
export default function FirstRunProviderSetup({
  providers,
  loading = false,
  loadFailed = false,
  onConnected,
  onSkip,
  onContinue,
  onRetry,
  onOpenSettings,
  sharing = false,
  onSharingChange,
  embedded = false,
  onBack,
  continueLabel = 'Continue',
}: FirstRunProviderSetupProps) {
  const reduceMotion = useReducedMotion();
  const motionDuration = reduceMotion ? 0 : MOTION_SECONDS;

  const [selected, setSelected] = useState(FIRST_RUN_PROVIDERS[0].id);
  const [dialogFor, setDialogFor] = useState<string | null>(null);
  const [detected, setDetected] = useState<DiscoveredProviderSource[]>([]);
  const [importingSourceId, setImportingSourceId] = useState<string | null>(null);
  const [importFailure, setImportFailure] = useState<{
    source: DiscoveredProviderSource;
    message: string;
  } | null>(null);
  // Imported locally: READY shows immediately, before the provider list refresh
  // lands. Reconciled below so a blocked key cannot leave a false READY.
  const [imported, setImported] = useState<{ provider: string; label: string } | null>(null);
  const tileRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const continueRef = useRef<HTMLButtonElement | null>(null);
  // Once the person picks a tile (click, Enter, arrows) detection must not move
  // the selection or the focus out from under them.
  const userPicked = useRef(false);
  const setupFocusDone = useRef(false);

  const usable = usableProviderRow(providers);
  const ready = Boolean(usable) || imported !== null;
  const readyProvider = usable?.provider ?? imported?.provider;
  const readyLabel = usable ? firstRunProviderLabel(usable) : imported?.label;
  const blocked = hasBlockedProvider(providers);
  const dialogDefinition = dialogFor ? firstRunProvider(dialogFor) : undefined;
  const dialogStatus = dialogFor ? firstRunProviderStatus(dialogFor, providers) : undefined;

  // Existing logins are read once when the screen appears. The backend does
  // the scan (bounded, read-only, never returning a secret); a failed scan is
  // just an empty section and must not block manual setup.
  useEffect(() => {
    let cancelled = false;
    void providerDiscoverExisting()
      .then((rows) => {
        if (!cancelled) setDetected(rows);
      })
      .catch(() => {
        if (!cancelled) setDetected([]);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // Preselect the best tile once detection answers: an importable source
  // first, otherwise the first tile. Focus follows only while it is still ours
  // (nothing focused, or the tile we selected ourselves).
  useEffect(() => {
    if (userPicked.current) return;
    const next = preferredFirstRunProvider(detected);
    if (next === selected) return;
    const active = document.activeElement;
    const focusWasOurs =
      !active ||
      active === document.body ||
      tileRefs.current.some((node) => node === active);
    setSelected(next);
    if (focusWasOurs) {
      const index = FIRST_RUN_PROVIDERS.findIndex((entry) => entry.id === next);
      tileRefs.current[index]?.focus();
    }
  }, [detected, selected]);

  // A local import is READY until the refreshed provider list disagrees. If it
  // reports no usable provider (for example a key the plan blocks), fall back
  // to SETUP instead of claiming success.
  useEffect(() => {
    if (!imported || providers.length === 0) return;
    if (usableProviderRow(providers)) return;
    setImported(null);
  }, [imported, providers]);

  // Focus Continue exactly once per entry into READY. If a dialog is open when
  // READY lands, wait for it to close so focus is never moved behind the trap.
  const previousReady = useRef(ready);
  const readyFocusPending = useRef(ready);
  useEffect(() => {
    if (ready && !previousReady.current) readyFocusPending.current = true;
    previousReady.current = ready;
    if (!ready || loading || dialogFor || !readyFocusPending.current) return;
    readyFocusPending.current = false;
    continueRef.current?.focus();
  }, [ready, loading, dialogFor]);

  // SETUP opens with focus on the selected tile so arrows work immediately.
  // READY opens on Continue (above), so this runs once and never steals later.
  useEffect(() => {
    if (setupFocusDone.current) return;
    setupFocusDone.current = true;
    if (ready) return;
    const index = FIRST_RUN_PROVIDERS.findIndex((entry) => entry.id === selected);
    tileRefs.current[index]?.focus();
  }, [ready, selected]);

  const importDetected = useCallback(
    async (source: DiscoveredProviderSource) => {
      if (!source.usable || importingSourceId) return;
      setImportFailure(null);
      setImportingSourceId(source.id);
      try {
        await providerImportExisting(source.id);
        setDetected((rows) => rows.filter((row) => row.id !== source.id));
        setImported({
          provider: source.provider,
          label: firstRunProvider(source.provider)?.label ?? source.label,
        });
        onConnected();
      } catch (cause) {
        setImportFailure({
          source,
          message: cause instanceof Error ? cause.message : String(cause),
        });
      } finally {
        setImportingSourceId(null);
      }
    },
    [importingSourceId, onConnected],
  );

  const openProvider = useCallback((provider: string) => {
    userPicked.current = true;
    setSelected(provider);
    setDialogFor(provider);
  }, []);

  const closeDialog = useCallback(() => setDialogFor(null), []);

  const onTileKeyDown = useCallback(
    (event: React.KeyboardEvent<HTMLButtonElement>, index: number) => {
      const last = FIRST_RUN_PROVIDERS.length - 1;
      let next: number | null = null;
      if (event.key === 'ArrowRight' || event.key === 'ArrowDown') {
        next = index >= last ? 0 : index + 1;
      } else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') {
        next = index <= 0 ? last : index - 1;
      } else if (event.key === 'Home') {
        next = 0;
      } else if (event.key === 'End') {
        next = last;
      }
      if (next === null) return;
      event.preventDefault();
      userPicked.current = true;
      setSelected(FIRST_RUN_PROVIDERS[next].id);
      tileRefs.current[next]?.focus();
    },
    [],
  );

  const summary = loading
    ? 'Checking provider status'
    : loadFailed
      ? 'Provider status could not be read'
      : ready
        ? 'Ready to start'
        : blocked
          ? 'A saved key is not usable yet'
          : 'No provider connected';

  const openProviderLink = useCallback((href: string) => {
    void openUrl(href).catch(() => {});
  }, []);

  return (
    <section
      className={embedded ? 'frp-provider-step' : 'frp-screen'}
      aria-labelledby={embedded ? undefined : 'frp-title'}
      aria-label={embedded ? 'Model provider' : undefined}
    >
      <motion.div
        className={`frp-band${embedded ? ' frp-embedded' : ''}`}
        data-state={ready ? 'ready' : 'setup'}
        initial={reduceMotion ? false : { opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.24, ease: EASE }}
      >
        {!embedded && (
          <div className="frp-intro">
            <h1 id="frp-title" className="frp-title">
              Set up an agent
            </h1>
            <p className="frp-subtitle">One model provider is enough.</p>
          </div>
        )}

        <AnimatePresence initial={false}>
          {ready && (
            <motion.div
              key="ready"
              className="frp-ready"
              role="status"
              initial={reduceMotion ? false : { opacity: 0, height: 0 }}
              animate={{ opacity: 1, height: 'auto' }}
              exit={reduceMotion ? { opacity: 0 } : { opacity: 0, height: 0 }}
              transition={{ duration: motionDuration, ease: EASE }}
            >
              <span className="frp-ready-mark" aria-hidden="true">
                {readyProvider && <ProviderMark provider={readyProvider} size={18} />}
              </span>
              <span className="frp-ready-copy">
                <span className="frp-ready-name">{readyLabel}</span>
                <span className="frp-ready-note">Connected. Continue when ready.</span>
              </span>
              <span className="frp-ready-check" aria-hidden="true">
                <PhosphorIcon icon={Check01Icon} size={14} strokeWidth={2} color="currentColor" />
              </span>
            </motion.div>
          )}
        </AnimatePresence>

        <AnimatePresence initial={false}>
          {!ready && detected.length > 0 && (
            <motion.section
              key="found"
              className="frp-found"
              aria-labelledby="frp-found-title"
              initial={reduceMotion ? false : { opacity: 0, height: 0 }}
              animate={{ opacity: 1, height: 'auto' }}
              exit={reduceMotion ? { opacity: 0 } : { opacity: 0, height: 0 }}
              transition={{ duration: motionDuration, ease: EASE }}
            >
              <h2 id="frp-found-title" className="frp-found-title">
                Found on this computer
              </h2>
              <div className="frp-found-rows">
                {detected.map((source) => {
                  const importing = importingSourceId === source.id;
                  return (
                    <div
                      key={source.id}
                      className="frp-found-row"
                      aria-busy={importing || undefined}
                    >
                      <span className="frp-found-mark" aria-hidden="true">
                        <ProviderMark
                          provider={source.provider}
                          size={14}
                          muted={!source.usable}
                        />
                      </span>
                      <span className="frp-found-copy">
                        <span className="frp-found-label">{source.label}</span>
                        <span className="frp-found-path">{source.source_path}</span>
                      </span>
                      {source.usable ? (
                        <button
                          type="button"
                          className="frp-found-use"
                          aria-label={`Use ${source.label}`}
                          disabled={importing || Boolean(importingSourceId)}
                          onClick={() => void importDetected(source)}
                        >
                          {importing ? 'Using…' : 'Use'}
                        </button>
                      ) : (
                        <span className="frp-found-hint" title={source.reason ?? 'Detected'}>
                          {source.reason ?? 'Detected'}
                        </span>
                      )}
                    </div>
                  );
                })}
              </div>
              {importFailure && (
                <div className="frp-found-error" role="alert">
                  <span>{importFailure.message}</span>
                  <button
                    type="button"
                    className="frp-link"
                    disabled={Boolean(importingSourceId)}
                    onClick={() => void importDetected(importFailure.source)}
                  >
                    <PhosphorIcon
                      icon={RefreshIcon}
                      size={11}
                      strokeWidth={1.8}
                      color="currentColor"
                    />
                    Retry
                  </button>
                </div>
              )}
            </motion.section>
          )}
        </AnimatePresence>

        <div className="frp-grid" role="radiogroup" aria-label="Model provider">
          {FIRST_RUN_PROVIDERS.map((provider, index) => {
            const status = firstRunProviderStatus(provider.id, providers);
            const active = selected === provider.id;
            return (
              <button
                key={provider.id}
                ref={(node) => {
                  tileRefs.current[index] = node;
                }}
                type="button"
                role="radio"
                aria-checked={active}
                aria-haspopup="dialog"
                tabIndex={active ? 0 : -1}
                className="frp-tile"
                data-active={active || undefined}
                title={status.detail}
                onClick={() => openProvider(provider.id)}
                onKeyDown={(event) => onTileKeyDown(event, index)}
              >
                <span className="frp-tile-top">
                  <span className="frp-tile-mark" aria-hidden="true">
                    <ProviderMark provider={provider.id} size={18} muted={!active} />
                  </span>
                  <span
                    className="frp-tile-glyph"
                    data-tone={toneForKind(status.kind)}
                    aria-hidden="true"
                  >
                    <TileGlyph kind={status.kind} loading={loading} />
                  </span>
                </span>
                <span className="frp-tile-name">{provider.label}</span>
                <span className="frp-tile-action" data-tone={toneForKind(status.kind)}>
                  {tileAction(status.kind, loading)}
                </span>
              </button>
            );
          })}
        </div>

        <footer className="frp-foot">
          <div className="frp-foot-note" aria-live="polite">
            <span role={loadFailed ? 'alert' : undefined}>{summary}</span>
            {loadFailed && (
              <button type="button" className="frp-link" onClick={onRetry}>
                <PhosphorIcon icon={RefreshIcon} size={11} strokeWidth={1.8} color="currentColor" />
                Retry
              </button>
            )}
            <button type="button" className="frp-link" onClick={onOpenSettings}>
              Settings → Providers
            </button>
          </div>
          {onSharingChange && !embedded && (
            <label className="frp-sharing">
              <input
                type="checkbox"
                checked={sharing}
                onChange={(event) => onSharingChange(event.target.checked)}
              />
              <span>
                <strong>Share lessons across my projects</strong>
                <small>
                  Optional. Outcomes stay in the local database, and source episodes are
                  never shared. You can turn this off later.
                </small>
              </span>
            </label>
          )}
          <div className="frp-actions">
            {embedded && onBack && (
              <button type="button" className="frp-btn ghost" onClick={onBack}>
                Back
              </button>
            )}
            <button type="button" className="frp-btn ghost" onClick={onSkip}>
              Skip for now
            </button>
            <button
              ref={continueRef}
              type="button"
              className="frp-btn primary"
              disabled={!ready || loading}
              onClick={onContinue}
            >
              {continueLabel}
            </button>
          </div>
        </footer>
      </motion.div>

      {dialogDefinition && dialogStatus && (
        <Modal
          open
          onClose={closeDialog}
          ariaLabel={`Connect ${dialogDefinition.label}`}
          size="sm"
          style={{
            width: 440,
            maxWidth: 'calc(100vw - 32px)',
            padding: '20px 20px 16px',
            background: 'var(--bg-panel)',
            border: '1px solid var(--border-subtle)',
            borderRadius: 14,
          }}
        >
          <div className="frp-dialog">
            <div className="frp-dialog-top">
              <button type="button" className="frp-back" onClick={closeDialog}>
                <PhosphorIcon
                  icon={ArrowLeft01Icon}
                  size={12}
                  strokeWidth={1.8}
                  color="currentColor"
                />
                Providers
              </button>
              <button
                type="button"
                className="frp-link"
                onClick={() => openProviderLink(dialogDefinition.link.href)}
              >
                {dialogDefinition.link.label}
                <PhosphorIcon
                  icon={ArrowUpRight01Icon}
                  size={10}
                  strokeWidth={1.8}
                  color="currentColor"
                />
              </button>
            </div>

            <div className="frp-dialog-title">
              <span className="frp-dialog-mark" aria-hidden="true">
                <ProviderMark provider={dialogDefinition.id} size={20} />
              </span>
              <div className="frp-dialog-heading">
                <h2>{dialogDefinition.label}</h2>
                <span
                  className="frp-dialog-status"
                  data-tone={toneForKind(dialogStatus.kind)}
                >
                  {loading ? 'Checking' : dialogStatus.label}
                </span>
              </div>
            </div>

            <p className="frp-dialog-guidance">{dialogDefinition.guidance}</p>

            {dialogStatus.kind !== 'not_connected' && (
              <p className="frp-dialog-detail" data-tone={toneForKind(dialogStatus.kind)}>
                {dialogStatus.detail}
              </p>
            )}

            {dialogStatus.actions.length > 0 && (
              <div className="frp-dialog-links">
                {dialogStatus.actions.map((action) => (
                  <button
                    key={action.href}
                    type="button"
                    className="frp-link"
                    onClick={() => openProviderLink(action.href)}
                  >
                    {action.label}
                    <PhosphorIcon
                      icon={ArrowUpRight01Icon}
                      size={10}
                      strokeWidth={1.8}
                      color="currentColor"
                    />
                  </button>
                ))}
              </div>
            )}

            {/* A saved-but-blocked key is already linked. The shared card is for
                linking; next steps belong to typed status + provider settings. */}
            {(dialogStatus.kind === 'not_connected' || dialogStatus.kind === 'available') && (
              <div className="frp-account">
                <ProviderAccountCard
                  provider={dialogDefinition.id}
                  label={dialogDefinition.label}
                  accentHex="var(--accent-2)"
                  quiet
                  onConnected={onConnected}
                />
              </div>
            )}

            <div className="frp-dialog-actions">
              <button type="button" className="frp-link" onClick={onOpenSettings}>
                Settings → Providers
              </button>
              <button type="button" className="frp-btn primary" onClick={closeDialog}>
                {dialogStatus.kind === 'available' ? 'Done' : 'Close'}
              </button>
            </div>
          </div>
        </Modal>
      )}
    </section>
  );
}
