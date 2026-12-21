import { useCallback, useEffect, useMemo, useState } from 'react';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
  ArrowSquareOutIcon,
  GlobeIcon,
  SignOutIcon,
  UserCircleIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../PhosphorIcon';
import { Section, SettingRow } from '../../../packages/settings/shared';
import { useStore } from '../../../store';
import { useAlephUser } from '../../../auth/authUser';
import { requestSignOut } from '../../../auth/authEvents';
import { ALEPH_DASHBOARD_URL } from '../../../lib/api/aethlon';
import { remoteServerStatus, type RemoteServerStatus } from '../../../lib/api/remote';
import { remoteConsoleUrl } from '../../../lib/remote/pairing';
import { requestSettingsTab } from '../../../packages/settings/settingsNav';
import './profile-tab.css';

function readLocalProfile(): { name: string; email: string } {
  try {
    const raw = localStorage.getItem('haru:profile');
    if (!raw) return { name: '', email: '' };
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { name: '', email: '' };
    }
    const record = parsed as Record<string, unknown>;
    return {
      name: typeof record.name === 'string' ? record.name.trim() : '',
      email: typeof record.email === 'string' ? record.email.trim() : '',
    };
  } catch {
    return { name: '', email: '' };
  }
}

function initials(name: string): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  if (words.length === 0) return 'AU';
  if (words.length === 1) return words[0].slice(0, 2).toUpperCase();
  return `${words[0][0]}${words[words.length - 1][0]}`.toUpperCase();
}

function shortId(id: string): string {
  if (id.length <= 16) return id;
  return `${id.slice(0, 8)}…${id.slice(-4)}`;
}

async function openExternal(url: string): Promise<void> {
  try {
    await openUrl(url);
  } catch {
    window.open(url, '_blank', 'noopener,noreferrer');
  }
}

export default function ProfileTab() {
  const authUser = useAlephUser();
  const storeProfile = useStore((s) => s.profile);
  const localProfile = useMemo(() => readLocalProfile(), []);
  const [remote, setRemote] = useState<RemoteServerStatus | null>(null);

  useEffect(() => {
    let alive = true;
    void remoteServerStatus()
      .then((status) => {
        if (alive) setRemote(status ?? null);
      })
      .catch(() => {
        if (alive) setRemote(null);
      });
    return () => {
      alive = false;
    };
  }, []);

  const authEmail = authUser?.email?.trim() ?? '';
  const email = authEmail || localProfile.email || storeProfile.email?.trim() || '';
  const name =
    localProfile.name ||
    storeProfile.displayName?.trim() ||
    (email ? email.split('@')[0] : '') ||
    'Aleph User';
  const userId = authUser?.userId ?? '';
  const dashboardUrl = `${ALEPH_DASHBOARD_URL.replace(/\/+$/, '')}/dashboard`;
  const remoteUrl = remoteConsoleUrl(remote);

  const openDashboard = useCallback(() => {
    void openExternal(dashboardUrl);
  }, [dashboardUrl]);

  const openRemoteView = useCallback(() => {
    if (remoteUrl) void openExternal(remoteUrl);
  }, [remoteUrl]);

  const openRemoteSettings = useCallback(() => {
    requestSettingsTab('remote');
  }, []);

  return (
    <div className="haru-profile-page">
      <Section title="Account">
        <div className="haru-profile-card">
          <span className="haru-profile-avatar" aria-hidden="true">
            {initials(name)}
          </span>
          <div className="haru-profile-identity">
            <strong>{name}</strong>
            <span>{email || 'No email on this account'}</span>
            <span className="haru-profile-status">
              <span className="haru-profile-status-dot" aria-hidden="true" />
              {authUser ? 'Signed in to Aleph' : 'Not signed in'}
            </span>
          </div>
        </div>
      </Section>

      <Section title="Aleph">
        <div className="haru-profile-rows">
          <SettingRow
            label="Aleph dashboard"
            hint="Open your Aleph account dashboard for devices, workspace and billing."
          >
            <button type="button" className="haru-profile-link-btn" onClick={openDashboard}>
              Open dashboard
              <PhosphorIcon icon={ArrowSquareOutIcon} size={13} strokeWidth={1.8} color="currentColor" />
            </button>
          </SettingRow>
          <SettingRow
            label="Remote view"
            hint={
              remoteUrl
                ? 'Open the browser console for this computer from a paired device.'
                : 'Start local access in Remote settings to open the remote view.'
            }
          >
            <div className="haru-profile-btn-row">
              <button
                type="button"
                className="haru-profile-link-btn"
                disabled={!remoteUrl}
                onClick={openRemoteView}
                title={remoteUrl ? remoteUrl : 'Remote view is not running'}
              >
                <PhosphorIcon icon={GlobeIcon} size={13} strokeWidth={1.8} color="currentColor" />
                Open remote view
              </button>
              <button
                type="button"
                className="haru-profile-link-btn is-quiet"
                onClick={openRemoteSettings}
              >
                Remote settings
              </button>
            </div>
          </SettingRow>
        </div>
      </Section>

      <Section title="Session">
        <div className="haru-profile-rows">
          <SettingRow
            label="Signed-in account"
            hint={userId ? `User ID ${shortId(userId)}` : 'No verified Aleph session in this window.'}
          >
            <span className="haru-profile-id" title={userId || undefined}>
              <PhosphorIcon icon={UserCircleIcon} size={14} strokeWidth={1.7} color="currentColor" />
              {userId ? shortId(userId) : '—'}
            </span>
          </SettingRow>
          <SettingRow
            label="Sign out"
            hint="Clears the workspace from this window and returns to sign in."
          >
            <button
              type="button"
              className="haru-profile-link-btn is-danger"
              onClick={() => requestSignOut()}
            >
              <PhosphorIcon icon={SignOutIcon} size={13} strokeWidth={1.8} color="currentColor" />
              Sign out
            </button>
          </SettingRow>
        </div>
      </Section>
    </div>
  );
}
