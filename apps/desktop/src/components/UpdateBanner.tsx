import { useState } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { PhosphorIcon } from './PhosphorIcon';
import {
  DownloadSimpleIcon as Download01Icon,
  XIcon as Cancel01Icon,
  CaretDownIcon as ChevronDownIcon,
  CaretUpIcon as ChevronUpIcon,
  WarningCircleIcon as Alert02Icon,
} from '@phosphor-icons/react';
import { useStore } from '../store';
import { installUpdate } from '../lib/updater';

/**
 * Store-driven banner for an update that has already been announced by whoever
 * called `setUpdateAvailable`. It renders nothing on its own initiative, which is
 * why mounting it is a layout concern - see `docs/AUTO_UPDATE.md`.
 *
 * Installing deliberately does NOT call `checkForUpdates` again: the Rust side
 * keeps the pending update from the check that produced these notes, and a
 * second check could resolve to a different release than the one on screen.
 */
export default function UpdateBanner() {
  const updateAvailable = useStore((s) => s.updateAvailable);
  const dismissedVersion = useStore((s) => s.dismissedUpdateVersion);
  const dismissUpdate = useStore((s) => s.dismissUpdate);

  const [showNotes, setShowNotes] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  if (!updateAvailable) return null;
  if (dismissedVersion === updateAvailable.version) return null;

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

  return (
    <AnimatePresence>
      <motion.div
        className="update-banner"
        initial={{ height: 0, opacity: 0 }}
        animate={{ height: 'auto', opacity: 1 }}
        exit={{ height: 0, opacity: 0 }}
        transition={{ duration: 0.18, ease: 'easeOut' }}
      >
        <div className="update-banner-inner">
          <div className="update-banner-icon">
            <PhosphorIcon icon={Alert02Icon} size={15} strokeWidth={1.5} color="currentColor" />
          </div>
          <div className="update-banner-content">
            <div className="update-banner-header">
              <strong>Update available</strong>
              <span className="update-banner-version">v{updateAvailable.version}</span>
              {updateAvailable.date && (
                <span className="update-banner-date">
                  &mdash; {new Date(updateAvailable.date).toLocaleDateString()}
                </span>
              )}
            </div>
            {updateAvailable.notes && (
              <>
                <button
                  className="update-banner-notes-toggle"
                  onClick={() => setShowNotes(!showNotes)}
                >
                  {showNotes ? <PhosphorIcon icon={ChevronUpIcon} size={11} strokeWidth={2} color="currentColor" /> : <PhosphorIcon icon={ChevronDownIcon} size={11} strokeWidth={2} color="currentColor" />}
                  Release notes
                </button>
                {showNotes && (
                  <motion.pre
                    className="update-banner-notes"
                    initial={{ height: 0, opacity: 0 }}
                    animate={{ height: 'auto', opacity: 1 }}
                    transition={{ duration: 0.15 }}
                  >
                    {updateAvailable.notes}
                  </motion.pre>
                )}
              </>
            )}
            {error && <div className="update-banner-error">{error}</div>}
            {installing && (
              <div className="update-banner-progress">
                <div className="update-banner-progress-track">
                  <div
                    className="update-banner-progress-fill"
                    style={{ width: `${progress ?? 5}%` }}
                  />
                </div>
                <span>{progress === null ? 'Starting download…' : `Downloading… ${progress}%`}</span>
              </div>
            )}
          </div>
          <div className="update-banner-actions">
            {!installing && (
              <button className="update-banner-btn primary" onClick={handleInstall}>
                <PhosphorIcon icon={Download01Icon} size={13} strokeWidth={1.5} color="currentColor" /> Update now
              </button>
            )}
            <button
              className="update-banner-btn"
              onClick={dismissUpdate}
              disabled={installing}
            >
              <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.75} color="currentColor" /> Dismiss
            </button>
          </div>
        </div>
      </motion.div>
    </AnimatePresence>
  );
}