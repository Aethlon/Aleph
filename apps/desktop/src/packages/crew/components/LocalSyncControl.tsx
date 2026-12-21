/**
 * "Save to server" for a local device Crew profile.
 *
 * When an Aleph server is configured this creates or updates the matching
 * server agent (by id, then name) through the existing crew client. Without a
 * configured server the action is disabled with a quiet explanation instead of
 * firing a request that can only fail.
 */

import { useState } from 'react';
import { CloudArrowUpIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { syncLocalProfileToServer } from '../local';
import { toCrewError, type LocalBotProfile } from '../types';

export function LocalSyncControl({
  profile,
  serverConfigured,
  onSynced,
  notify,
}: {
  profile: LocalBotProfile;
  serverConfigured: boolean;
  onSynced?: () => void | Promise<void>;
  notify: (message: string, tone?: 'info' | 'error') => void;
}) {
  const [busy, setBusy] = useState(false);

  const sync = async () => {
    if (!serverConfigured || busy) return;
    setBusy(true);
    try {
      const result = await syncLocalProfileToServer(profile);
      notify(
        result.action === 'created'
          ? `${profile.name} was saved to the Aleph server.`
          : `${profile.name} was updated on the Aleph server.`,
      );
      await onSynced?.();
    } catch (cause) {
      notify(toCrewError(cause).message, 'error');
    } finally {
      setBusy(false);
    }
  };

  if (!serverConfigured) {
    return (
      <div className="crew-local-sync" data-available="false">
        <button
          type="button"
          className="crew-btn"
          disabled
          title="Connect an Aleph server to save this profile."
        >
          <PhosphorIcon icon={CloudArrowUpIcon} size={12} strokeWidth={1.8} color="currentColor" />
          Save to server
        </button>
        <span className="crew-hint crew-local-sync-hint">
          Connect an Aleph server in settings to save this local profile.
        </span>
      </div>
    );
  }

  return (
    <div className="crew-local-sync" data-available="true">
      <button
        type="button"
        className="crew-btn"
        disabled={busy}
        aria-busy={busy || undefined}
        onClick={() => void sync()}
      >
        <PhosphorIcon icon={CloudArrowUpIcon} size={12} strokeWidth={1.8} color="currentColor" />
        {busy ? 'Saving…' : 'Save to server'}
      </button>
    </div>
  );
}
