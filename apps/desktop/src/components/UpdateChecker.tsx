import { useState, useEffect, useCallback, useRef } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { PhosphorIcon } from './PhosphorIcon';
import {
  CaretUpIcon as ArrowUp01Icon,
  CheckCircleIcon as CheckmarkCircle02Icon,
  ArrowClockwiseIcon as RefreshIcon,
  XIcon as Cancel01Icon,
  WarningCircleIcon as AlertCircleIcon,
  DownloadSimpleIcon as Download01Icon,
  ArrowSquareOutIcon as ExternalLinkIcon,
} from '@phosphor-icons/react';
import { openUrl } from '@tauri-apps/plugin-opener';
import { getVersion } from '@tauri-apps/api/app';
import { Loader } from '../packages/motion';
import { checkForUpdates, installUpdate, updaterStatus, type UpdateCheckResult } from '../lib/updater';
import { APP_VERSION } from '../lib/version';
import { useStore } from '../store';

const RELEASES_URL = 'https://github.com/Aethlon/Aleph/releases';

/**
 * The update surface the user opens deliberately (TitleBar). It replaces the
 * previous version of this component, which fetched `api.github.com` from the
 * webview, compared tags against a hardcoded `0.1.0`, fabricated an
 * "up to date" release whenever the request failed, and then handed the user to
 * a browser - i.e. it was a release-page link, not an updater. Everything now
 * goes through `lib/updater.ts` -> registered Rust commands.
 *
 * It is also the only thing that knows an update arrived, so a successful check
 * publishes into `uiStore.updateAvailable`. `UpdateBanner` renders off that
 * state; without this the banner was unreachable, because the check only runs
 * when the popover is opened and `updateAvailable` was set by nothing but tests.
 */
export default function UpdateChecker() {
  const [version, setVersion] = useState(APP_VERSION);
  const [checking, setChecking] = useState(false);
  const [result, setResult] = useState<UpdateCheckResult | null>(null);
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isOpen, setIsOpen] = useState(false);
  const popoverRef = useRef<HTMLDivElement>(null);
  const checkedRef = useRef(false);
  const setUpdateAvailable = useStore((s) => s.setUpdateAvailable);

  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => setVersion(APP_VERSION));
  }, []);

  const runCheck = useCallback(async () => {
    setChecking(true);
    setError(null);
    try {
      const next = await checkForUpdates();
      setResult(next);
      // Publish so the dismissible banner can show the update without the user
      // having to find this popover first. A `null` here is a real "nothing to
      // report", not an error path - an offline check must not clear a banner
      // the user has not acted on, so only a configured check writes.
      if (next.configured) {
        setUpdateAvailable(
          next.update
            ? {
                version: next.update.version,
                notes: next.update.notes,
                date: next.update.date ?? null,
                forceUpdate: next.update.forceUpdate,
              }
            : null,
        );
      }
      if (next.configured && next.update) {
        try {
          const status = await updaterStatus();
          if (status.currentVersion) setVersion(status.currentVersion);
        } catch {
          // A status refresh is cosmetic; the check already succeeded.
        }
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setChecking(false);
    }
  }, [setUpdateAvailable]);

  // Check when the popover is first opened rather than on mount: a background
  // poll on every launch is network traffic the user never asked for.
  useEffect(() => {
    if (!isOpen || checkedRef.current) return;
    checkedRef.current = true;
    runCheck();
  }, [isOpen, runCheck]);

  useEffect(() => {
    const handleClickOutside = (e: MouseEvent) => {
      if (popoverRef.current && !popoverRef.current.contains(e.target as Node)) {
        setIsOpen(false);
      }
    };
    if (isOpen) {
      document.addEventListener('mousedown', handleClickOutside);
    }
    return () => document.removeEventListener('mousedown', handleClickOutside);
  }, [isOpen]);

  const update = result?.configured ? result.update : null;

  const handleInstall = async () => {
    setInstalling(true);
    setError(null);
    setProgress(null);
    try {
      await installUpdate((p) => {
        if (p.total && p.total > 0) {
          setProgress(Math.min(100, Math.round((p.downloaded / p.total) * 100)));
        }
      });
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setInstalling(false);
      setProgress(null);
    }
  };

  const accent = update ? 'var(--accent)' : 'var(--text-dim)';

  return (
    <div style={{ position: 'relative' }} className="haru-no-drag">
      <motion.button
        onClick={() => setIsOpen(!isOpen)}
        whileTap={{ scale: 0.96 }}
        title={update ? `Update available: v${update.version}` : `Aleph v${version}`}
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 4,
          padding: '1px 4px',
          borderRadius: 6,
          border: 'none',
          background: 'transparent',
          color: accent,
          fontSize: 'var(--font-3xs)',
          fontFamily: 'var(--font-mono, monospace)',
          cursor: 'pointer',
          transition: 'color 0.2s ease',
          letterSpacing: '0.02em',
        }}
      >
        {update && <PhosphorIcon icon={ArrowUp01Icon} size={9} strokeWidth={1.5} color="var(--accent)" />}
        <span>{update ? `v${update.version}` : `v${version}`}</span>
      </motion.button>

      <AnimatePresence>
        {isOpen && (
          <motion.div
            ref={popoverRef}
            initial={{ opacity: 0, y: 6, scale: 0.95 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 6, scale: 0.95 }}
            transition={{ duration: 0.15, ease: [0.16, 1, 0.3, 1] }}
            style={{
              position: 'absolute',
              top: 'calc(100% + 6px)',
              right: 0,
              width: 280,
              padding: 14,
              borderRadius: 'var(--radius-card)',
              background: 'var(--bg-panel)',
              backdropFilter: 'blur(16px)',
              border: '1px solid var(--border-strong)',
              boxShadow: 'var(--elevation-modal)',
              zIndex: 9999,
              color: 'var(--text-main)',
            }}
          >
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', marginBottom: 10 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                {checking ? (
                  <Loader variant="dots" size={3} gap={2} style={{ color: 'var(--text-dim)' }} />
                ) : update ? (
                  <PhosphorIcon icon={ArrowUp01Icon} size={16} strokeWidth={1.5} color="var(--accent)" />
                ) : result && !result.configured ? (
                  <PhosphorIcon icon={AlertCircleIcon} size={16} strokeWidth={1.5} color="var(--text-dim)" />
                ) : (
                  <PhosphorIcon icon={CheckmarkCircle02Icon} size={16} strokeWidth={1.5} color="var(--success)" />
                )}
                <span style={{ fontSize: 'var(--font-sm)', fontWeight: 600 }}>
                  {checking
                    ? 'Checking…'
                    : update
                      ? 'Update available'
                      : result && !result.configured
                        ? 'Updates unavailable'
                        : 'Up to date'}
                </span>
              </div>
              <button
                onClick={() => setIsOpen(false)}
                aria-label="Close"
                style={{ background: 'none', border: 'none', color: 'var(--text-dim)', cursor: 'pointer', padding: 2 }}
              >
                <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.75} color="currentColor" />
              </button>
            </div>

            <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', marginBottom: 12, lineHeight: 1.5 }}>
              {error ? (
                <span style={{ color: 'var(--danger)' }}>{error}</span>
              ) : update ? (
                <>
                  New version <strong style={{ color: 'var(--accent)' }}>v{update.version}</strong> is signed and
                  ready to install.
                </>
              ) : result && !result.configured ? (
                <>
                  Updates are not configured in this build.
                  {result.reason ? (
                    <div style={{ marginTop: 4, color: 'var(--text-dim)' }}>{result.reason}</div>
                  ) : null}
                </>
              ) : (
                <>
                  Aleph <strong>v{version}</strong> is the latest version.
                </>
              )}
            </div>

            {update?.notes && (
              <div
                style={{
                  fontSize: 'var(--font-2xs)',
                  color: 'var(--text-muted)',
                  background: 'var(--overlay-hover)',
                  border: '1px solid var(--border)',
                  borderRadius: 7,
                  padding: '6px 8px',
                  marginBottom: 12,
                  maxHeight: 120,
                  overflowY: 'auto',
                  whiteSpace: 'pre-wrap',
                  lineHeight: 1.45,
                }}
              >
                {update.notes}
              </div>
            )}

            {installing && (
              <div style={{ marginBottom: 12 }}>
                <div
                  style={{
                    height: 3,
                    borderRadius: 2,
                    background: 'var(--border)',
                    overflow: 'hidden',
                    marginBottom: 5,
                  }}
                >
                  <div
                    style={{
                      height: '100%',
                      width: `${progress ?? 5}%`,
                      background: 'var(--accent)',
                      transition: 'width 0.18s ease',
                    }}
                  />
                </div>
                <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
                  {progress === null ? 'Starting download…' : `Downloading ${progress}%`}
                </span>
              </div>
            )}

            <div style={{ display: 'flex', gap: 6 }}>
              {update && !installing && (
                <button
                  onClick={handleInstall}
                  style={{
                    flex: 1,
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'center',
                    gap: 5,
                    padding: '6px 10px',
                    borderRadius: 7,
                    border: 'none',
                    background: 'var(--accent)',
                    color: 'var(--bg-deep)',
                    fontSize: 'var(--font-xs)',
                    fontWeight: 500,
                    cursor: 'pointer',
                  }}
                >
                  <PhosphorIcon icon={Download01Icon} size={12} strokeWidth={1.5} color="currentColor" />
                  <span>Install update</span>
                </button>
              )}

              {result && !result.configured && !error && (
                <button
                  onClick={() => openUrl(RELEASES_URL).catch(() => window.open(RELEASES_URL, '_blank'))}
                  style={{
                    flex: 1,
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'center',
                    gap: 5,
                    padding: '6px 10px',
                    borderRadius: 7,
                    border: 'none',
                    background: 'var(--accent)',
                    color: 'var(--bg-deep)',
                    fontSize: 'var(--font-xs)',
                    fontWeight: 500,
                    cursor: 'pointer',
                  }}
                >
                  <span>Open releases</span>
                  <PhosphorIcon icon={ExternalLinkIcon} size={12} strokeWidth={1.5} color="currentColor" />
                </button>
              )}

              <button
                onClick={() => {
                  checkedRef.current = true;
                  runCheck();
                }}
                disabled={checking || installing}
                style={{
                  flex: update || (result && !result.configured) ? 'none' : 1,
                  padding: '6px 10px',
                  borderRadius: 7,
                  border: '1px solid var(--border)',
                  background: 'var(--overlay-hover)',
                  color: 'var(--text-main)',
                  fontSize: 'var(--font-2xs)',
                  cursor: checking || installing ? 'default' : 'pointer',
                  opacity: checking || installing ? 0.6 : 1,
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'center',
                  gap: 4,
                }}
              >
                {checking ? (
                  <Loader variant="dots" size={3} gap={2} style={{ color: 'var(--text-dim)' }} />
                ) : (
                  <PhosphorIcon icon={RefreshIcon} size={11} strokeWidth={1.5} color="currentColor" />
                )}
                <span>Check for updates</span>
              </button>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}