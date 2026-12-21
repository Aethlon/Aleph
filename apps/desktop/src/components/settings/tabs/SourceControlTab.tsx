import { useCallback, useEffect, useState } from 'react';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  CheckCircleIcon as CheckmarkCircle01Icon,
  TrashIcon as Delete02Icon,
  GitBranchIcon,
  GlobeIcon as Globe02Icon,
  KeyIcon as Key01Icon,
  ArrowSquareOutIcon as LinkSquare02Icon,
  LockIcon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import { openExternalUrl } from '../../../lib/api/system';
import { describeGithubOAuthError } from '../../../lib/githubOAuth';
import {
  scmAuthorizeDirectory,
  scmDeleteProviderConnection,
  scmDetectSshKeys,
  scmGithubDevicePoll,
  scmGithubDeviceStart,
  scmGithubOAuthConfig as scmGithubOAuthConfig,
  scmGithubOAuthSetConfig,
  scmListAuthorizedRoots,
  scmListProviderConnections,
  scmOriginLogin,
  scmRemoveAuthorizedDirectory,
  scmSaveProviderConnection,
  type GitHubOAuthConfig,
  type ScmOAuthDeviceStart,
  type ScmProviderConnection,
} from '../../../lib/api/scm';
import { useEditorSettings } from '../../../lib/editor/editorSettings';
import { F, GhostButton, Section, SettingRow, Switch } from '../../../packages/settings/shared';
import { Select } from '../../ui/Select';

export default function SourceControlTab() {
  const settings = useEditorSettings();
  const [connections, setConnections] = useState<ScmProviderConnection[]>([]);
  const [sshKeys, setSshKeys] = useState<string[]>([]);
  const [authRoots, setAuthRoots] = useState<string[]>([]);
  const [notice, setNotice] = useState<{
    text: string;
    tone: 'success' | 'error' | 'info';
  } | null>(null);
  const [busy, setBusy] = useState(false);

  // GitHub form state
  const [ghHost, setGhHost] = useState('github.com');
  const [ghPat, setGhPat] = useState('');
  const [ghClientId, setGhClientId] = useState('');
  const [ghClientSecret, setGhClientSecret] = useState('');
  const [ghConfig, setGhConfig] = useState<GitHubOAuthConfig | null>(null);
  const [ghDevice, setGhDevice] = useState<ScmOAuthDeviceStart | null>(null);

  // Vanta Origin form state
  const [originBaseUrl, setOriginBaseUrl] = useState('https://origin.vanta.dev');
  const [originAuthMode, setOriginAuthMode] = useState<'pat' | 'login'>('pat');
  const [originToken, setOriginToken] = useState('');
  const [originUser, setOriginUser] = useState('');
  const [originPass, setOriginPass] = useState('');

  // SSH form state
  const [sshProvider, setSshProvider] = useState<'github' | 'origin'>('github');
  const [sshHost, setSshHost] = useState('github.com');
  const [sshKeyPath, setSshKeyPath] = useState('');

  const loadAll = useCallback(async () => {
    try {
      const [conns, keys, roots, oauthConfig] = await Promise.all([
        scmListProviderConnections(),
        scmDetectSshKeys(),
        scmListAuthorizedRoots(),
        scmGithubOAuthConfig().catch(() => null),
      ]);
      setConnections(conns);
      setSshKeys(keys);
      if (!sshKeyPath && keys[0]) setSshKeyPath(keys[0]);
      setAuthRoots(roots);
      setGhConfig(oauthConfig);
      if (oauthConfig?.clientId) {
        setGhClientId((current) => current || oauthConfig.clientId || '');
      }
    } catch {
      /* ignore */
    }
  }, [sshKeyPath]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  const handleSaveGithubPat = async () => {
    if (!ghPat.trim()) return;
    setBusy(true);
    setNotice(null);
    try {
      const conn = await scmSaveProviderConnection({
        provider: 'github',
        label: `GitHub (${ghHost.trim() || 'github.com'})`,
        host: ghHost.trim() || 'github.com',
        authKind: 'pat',
        secret: ghPat.trim(),
        verify: true,
      });
      setGhPat('');
      await loadAll();
      setNotice({
        text: `Connected GitHub as ${conn.account ?? conn.host}. Token encrypted cleanly in Aleph store.`,
        tone: 'success',
      });
    } catch (e) {
      setNotice({ text: e instanceof Error ? e.message : String(e), tone: 'error' });
    } finally {
      setBusy(false);
    }
  };

  const handleSaveGithubOAuthApp = async () => {
    if (!ghClientId.trim()) {
      setNotice({ text: 'Enter the GitHub OAuth App Client ID first.', tone: 'error' });
      return;
    }
    setBusy(true);
    setNotice(null);
    try {
      const config = await scmGithubOAuthSetConfig(
        ghClientId.trim(),
        ghClientSecret.trim() || undefined,
      );
      setGhConfig(config);
      setGhClientSecret('');
      setNotice({
        text: `Saved Aleph GitHub OAuth app${config.clientSecretSet ? ' with encrypted client secret' : ''}.`,
        tone: 'success',
      });
    } catch (e) {
      setNotice({ text: e instanceof Error ? e.message : String(e), tone: 'error' });
    } finally {
      setBusy(false);
    }
  };

  const handleStartGithubDevice = async () => {
    setBusy(true);
    setNotice(null);
    try {
      // The dashboard broker owns the Aleph OAuth app; a local Client ID is
      // only used as a fallback when one is configured.
      const flow = await scmGithubDeviceStart(ghClientId.trim(), ghHost.trim() || 'github.com');
      setGhDevice(flow);
      void openExternalUrl(flow.verificationUrl).catch(() => {});
    } catch (e) {
      setNotice({ text: describeGithubOAuthError(e), tone: 'error' });
    } finally {
      setBusy(false);
    }
  };

  const handlePollGithubDevice = async () => {
    if (!ghDevice) return;
    setBusy(true);
    try {
      const conn = await scmGithubDevicePoll(ghDevice.flowId);
      if (conn) {
        setGhDevice(null);
        await loadAll();
        setNotice({ text: `Signed in to GitHub as ${conn.account ?? 'account'}.`, tone: 'success' });
      } else {
        setNotice({ text: 'Waiting for browser authorization…', tone: 'info' });
      }
    } catch (e) {
      setGhDevice(null);
      setNotice({ text: describeGithubOAuthError(e), tone: 'error' });
    } finally {
      setBusy(false);
    }
  };

  // Auto-poll the active GitHub device flow until approved, denied or expired.
  useEffect(() => {
    if (!ghDevice) return;
    let cancelled = false;
    let timer: number | undefined;
    const intervalMs = Math.max(ghDevice.intervalSecs || 5, 3) * 1000;
    const expiresAt = Date.now() + Math.max(ghDevice.expiresInSecs || 900, 30) * 1000;

    const tick = async () => {
      if (cancelled) return;
      if (Date.now() >= expiresAt) {
        setGhDevice(null);
        setNotice({ text: 'GitHub device code expired. Start sign-in again.', tone: 'error' });
        return;
      }
      try {
        const conn = await scmGithubDevicePoll(ghDevice.flowId);
        if (cancelled) return;
        if (conn) {
          setGhDevice(null);
          await loadAll();
          setNotice({
            text: `Signed in to GitHub as ${conn.account ?? 'account'}.`,
            tone: 'success',
          });
          return;
        }
        timer = window.setTimeout(() => void tick(), intervalMs);
      } catch (e) {
        if (cancelled) return;
        setGhDevice(null);
        setNotice({ text: describeGithubOAuthError(e), tone: 'error' });
      }
    };

    timer = window.setTimeout(() => void tick(), Math.min(intervalMs, 2500));
    return () => {
      cancelled = true;
      if (timer) window.clearTimeout(timer);
    };
  }, [ghDevice, loadAll]);

  const handleConnectOrigin = async () => {
    setBusy(true);
    setNotice(null);
    try {
      if (originAuthMode === 'pat') {
        if (!originToken.trim()) throw new Error('Enter your Origin Personal Access Token.');
        const conn = await scmSaveProviderConnection({
          provider: 'origin',
          label: 'Vanta Origin',
          host: originBaseUrl.trim(),
          baseUrl: originBaseUrl.trim(),
          authKind: 'pat',
          secret: originToken.trim(),
          verify: true,
        });
        setOriginToken('');
        setNotice({ text: `Connected Vanta Origin as ${conn.account ?? conn.host}.`, tone: 'success' });
      } else {
        if (!originUser.trim() || !originPass) throw new Error('Enter username and password.');
        const conn = await scmOriginLogin(originBaseUrl.trim(), originUser.trim(), originPass);
        setOriginPass('');
        setNotice({ text: `Signed in to Origin as ${conn.account ?? originUser}.`, tone: 'success' });
      }
      await loadAll();
    } catch (e) {
      setNotice({ text: e instanceof Error ? e.message : String(e), tone: 'error' });
    } finally {
      setBusy(false);
    }
  };

  const handleSaveSsh = async () => {
    if (!sshKeyPath.trim() || !sshHost.trim()) return;
    setBusy(true);
    setNotice(null);
    try {
      await scmSaveProviderConnection({
        provider: sshProvider,
        label: `SSH (${sshHost.trim()})`,
        host: sshHost.trim(),
        authKind: 'ssh',
        sshKeyPath: sshKeyPath.trim(),
        verify: false,
      });
      await loadAll();
      setNotice({ text: `Configured SSH key for ${sshHost.trim()}.`, tone: 'success' });
    } catch (e) {
      setNotice({ text: e instanceof Error ? e.message : String(e), tone: 'error' });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 8, maxWidth: 680 }}>
      {notice && (
        <div
          role="status"
          style={{
            padding: '8px 12px',
            borderRadius: 'var(--radius-input)',
            border: `1px solid ${
              notice.tone === 'success'
                ? 'var(--success)'
                : notice.tone === 'info'
                  ? 'var(--border-strong)'
                  : 'var(--error)'
            }`,
            color:
              notice.tone === 'success'
                ? 'var(--success)'
                : notice.tone === 'info'
                  ? 'var(--text-muted)'
                  : 'var(--error)',
            fontSize: 'var(--font-2xs)',
            fontFamily: F.sans,
          }}
        >
          {notice.text}
        </div>
      )}

      {/* Connected Hosting Accounts */}
      <Section
        title="Connected Accounts"
        action={
          <GhostButton onClick={() => void loadAll()}>
            <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.6} color="currentColor" />
            Refresh
          </GhostButton>
        }
      >
        <p style={{ margin: '0 0 12px', fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans }}>
          Credentials are encrypted with AES-256-GCM at rest and mirrored optionally to your OS Git credential store. Raw tokens are never sent to LLMs, logs, or UI state.
        </p>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          {connections.length === 0 && (
            <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
              No GitHub or Vanta Origin accounts connected yet. Local Git remains fully usable without authentication.
            </div>
          )}
          {connections.map((c) => (
            <div
              key={c.id}
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                padding: '10px 12px',
                borderRadius: 'var(--radius-input)',
                border: '1px solid var(--border-subtle)',
                background: 'var(--bg-card)',
                gap: 10,
              }}
            >
              <div style={{ minWidth: 0 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 7, fontSize: 'var(--font-xs)', fontWeight: 500 }}>
                  <PhosphorIcon
                    icon={c.connected ? CheckmarkCircle01Icon : LockIcon}
                    size={14}
                    strokeWidth={1.7}
                    color={c.connected ? 'var(--success)' : 'var(--text-dim)'}
                  />
                  <span>{c.label}</span>
                  <span style={{ fontSize: 'calc(var(--font-3xs) * 0.79)', color: 'var(--text-dim)', fontFamily: F.mono }}>
                    {c.provider} · {c.authKind.toUpperCase()}
                  </span>
                </div>
                <div style={{ fontSize: 'calc(var(--font-3xs) * 0.79)', color: 'var(--text-dim)', fontFamily: F.mono, marginTop: 2 }}>
                  {c.host}
                  {c.account ? ` · @${c.account}` : ''}
                  {c.tokenPreview ? ` · ${c.tokenPreview}` : ''}
                  {c.sshKeyPath ? ` · ${c.sshKeyPath}` : ''}
                </div>
              </div>
              <GhostButton
                tone="danger"
                onClick={() =>
                  void scmDeleteProviderConnection(c.id).then(() => loadAll())
                }
              >
                <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.6} color="currentColor" />
                Disconnect
              </GhostButton>
            </div>
          ))}
        </div>
      </Section>

      {/* Connect GitHub */}
      <Section title="GitHub Authorization">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          <div style={{ display: 'flex', gap: 8 }}>
            <input
              type="text"
              value={ghHost}
              onChange={(e) => setGhHost(e.target.value)}
              placeholder="github.com"
              style={inputStyle}
              aria-label="GitHub host"
            />
            <input
              type="password"
              value={ghPat}
              onChange={(e) => setGhPat(e.target.value)}
              placeholder="Personal access token (repo scope)…"
              style={{ ...inputStyle, flex: 2 }}
              aria-label="GitHub personal access token"
            />
            <GhostButton onClick={() => void handleSaveGithubPat()} disabled={busy || !ghPat.trim()}>
              <PhosphorIcon icon={Key01Icon} size={12} strokeWidth={1.6} color="currentColor" />
              Connect PAT
            </GhostButton>
          </div>

          <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
            <input
              type="text"
              value={ghClientId}
              onChange={(e) => setGhClientId(e.target.value)}
              placeholder={ghConfig?.configured ? `Configured (${ghConfig.source ?? 'backend'})` : 'OAuth App Client ID'}
              style={inputStyle}
              aria-label="GitHub OAuth Client ID"
            />
            <GhostButton
              onClick={() => void handleSaveGithubOAuthApp()}
              disabled={busy || !ghClientId.trim()}
            >
              Save OAuth App
            </GhostButton>
            {!ghDevice ? (
              <GhostButton onClick={() => void handleStartGithubDevice()} disabled={busy}>
                <PhosphorIcon icon={LinkSquare02Icon} size={12} strokeWidth={1.6} color="currentColor" />
                Connect GitHub
              </GhostButton>
            ) : (
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <code style={{ fontFamily: F.mono, fontSize: 'calc(var(--font-3xs) * 0.86)', color: 'var(--accent)' }}>
                  Code: {ghDevice.userCode}
                </code>
                <GhostButton onClick={() => void handlePollGithubDevice()} disabled={busy}>
                  Verify Authorized
                </GhostButton>
              </div>
            )}
          </div>
          <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
            <input
              type="password"
              value={ghClientSecret}
              onChange={(e) => setGhClientSecret(e.target.value)}
              placeholder="OAuth App Client Secret (optional, encrypted)"
              style={{ ...inputStyle, flex: 2 }}
              aria-label="GitHub OAuth Client Secret"
            />
          </div>
          {ghConfig && (
            <p style={{ margin: 0, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans, lineHeight: 1.5 }}>
              {ghConfig.configured
                ? `Aleph OAuth app ready (${ghConfig.source ?? 'configured'}).`
                : 'Create a GitHub OAuth App at github.com/settings/applications/new, enable Device Flow, then save its Client ID here.'}
              {' '}Callback URL: <code style={{ fontFamily: F.mono }}>{ghConfig.callbackUrl}</code>
            </p>
          )}
        </div>
      </Section>

      {/* Connect Vanta Origin */}
      <Section title="Vanta Origin Authorization">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
            <input
              type="url"
              value={originBaseUrl}
              onChange={(e) => setOriginBaseUrl(e.target.value)}
              placeholder="https://origin.vanta.dev"
              style={inputStyle}
              aria-label="Vanta Origin server URL"
            />
            <button
              type="button"
              onClick={() => setOriginAuthMode('pat')}
              style={pillStyle(originAuthMode === 'pat')}
            >
              Access Token
            </button>
            <button
              type="button"
              onClick={() => setOriginAuthMode('login')}
              style={pillStyle(originAuthMode === 'login')}
            >
              Sign In
            </button>
          </div>

          {originAuthMode === 'pat' ? (
            <div style={{ display: 'flex', gap: 8 }}>
              <input
                type="password"
                value={originToken}
                onChange={(e) => setOriginToken(e.target.value)}
                placeholder="Vanta Origin Personal Access Token…"
                style={inputStyle}
                aria-label="Vanta Origin PAT"
              />
              <GhostButton onClick={() => void handleConnectOrigin()} disabled={busy || !originToken.trim()}>
                <PhosphorIcon icon={Globe02Icon} size={12} strokeWidth={1.6} color="currentColor" />
                Connect Origin
              </GhostButton>
            </div>
          ) : (
            <div style={{ display: 'flex', gap: 8 }}>
              <input
                type="text"
                value={originUser}
                onChange={(e) => setOriginUser(e.target.value)}
                placeholder="Username or email"
                style={inputStyle}
              />
              <input
                type="password"
                value={originPass}
                onChange={(e) => setOriginPass(e.target.value)}
                placeholder="Password"
                style={inputStyle}
              />
              <GhostButton
                onClick={() => void handleConnectOrigin()}
                disabled={busy || !originUser.trim() || !originPass}
              >
                Sign In
              </GhostButton>
            </div>
          )}
        </div>
      </Section>

      {/* SSH Transport Key */}
      <Section title="SSH Transport Credentials">
        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
          <Select
            ariaLabel="SSH transport provider"
            value={sshProvider}
            onChange={(value) => setSshProvider(value as 'github' | 'origin')}
            options={[
              { value: 'github', label: 'GitHub' },
              { value: 'origin', label: 'Origin' },
            ]}
            style={{ flex: '0 0 110px' }}
          />
          <input
            type="text"
            value={sshHost}
            onChange={(e) => setSshHost(e.target.value)}
            placeholder="Host (e.g. github.com)"
            style={{ ...inputStyle, flex: '0 0 150px' }}
          />
          <input
            type="text"
            value={sshKeyPath}
            onChange={(e) => setSshKeyPath(e.target.value)}
            placeholder={sshKeys[0] ?? '~/.ssh/id_ed25519'}
            style={inputStyle}
          />
          <GhostButton onClick={() => void handleSaveSsh()} disabled={busy || !sshKeyPath.trim()}>
            <PhosphorIcon icon={GitBranchIcon} size={12} strokeWidth={1.6} color="currentColor" />
            Bind SSH Key
          </GhostButton>
        </div>
      </Section>

      {/* Authorized Discovery Directories */}
      <Section
        title="Authorized Discovery Directories"
        action={
          <GhostButton
            onClick={() =>
              void openDialog({ directory: true, multiple: false, title: 'Authorize Folder' }).then(
                (dir) => {
                  if (typeof dir === 'string') {
                    return scmAuthorizeDirectory(dir).then(() => loadAll());
                  }
                },
              )
            }
          >
            Authorize folder…
          </GhostButton>
        }
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          {authRoots.length === 0 && (
            <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
              Aleph automatically scans open project workspaces. Authorize additional folders here for nested/monorepo discovery.
            </span>
          )}
          {authRoots.map((dir) => (
            <div
              key={dir}
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                padding: '6px 10px',
                borderRadius: 7,
                background: 'var(--bg-card)',
                border: '1px solid var(--border-subtle)',
                fontFamily: F.mono,
                fontSize: 'calc(var(--font-3xs) * 0.82)',
              }}
            >
              <span>{dir}</span>
              <GhostButton
                tone="danger"
                onClick={() => void scmRemoveAuthorizedDirectory(dir).then(() => loadAll())}
              >
                Remove
              </GhostButton>
            </div>
          ))}
        </div>
      </Section>

      {/* GitLens-Inspired Editor Toggles */}
      <Section title="Editor GitLens Integration">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          <SettingRow
            label="Inline Git blame annotations"
            hint="Shows subtle end-of-line commit author, time, and message on the active line"
          >
            <Switch
              on={settings.gitInlineBlame}
              onToggle={() => settings.setGitInlineBlame(!settings.gitInlineBlame)}
              label="Inline Git blame"
            />
          </SettingRow>
          <SettingRow
            label="Current line authorship HUD"
            hint="Compact authorship pill in the editor header row linking directly to commits"
          >
            <Switch
              on={settings.gitBlameHud}
              onToggle={() => settings.setGitBlameHud(!settings.gitBlameHud)}
              label="Current line authorship HUD"
            />
          </SettingRow>
          <SettingRow
            label="Blame age gutter markers"
            hint="Age-tinted commit indicators beside each line in the Monaco gutter"
          >
            <Switch
              on={settings.gitBlame}
              onToggle={() => settings.setGitBlame(!settings.gitBlame)}
              label="Blame gutter"
            />
          </SettingRow>
          <SettingRow
            label="Commit hover cards"
            hint="Rich commit details (hash, author, PR reference) when hovering blamed lines"
          >
            <Switch
              on={settings.gitCommitHover}
              onToggle={() => settings.setGitCommitHover(!settings.gitCommitHover)}
              label="Commit hover cards"
            />
          </SettingRow>
          <SettingRow
            label="Uncommitted change indicators"
            hint="Gutter and line marks highlighting working-tree additions and deletions"
          >
            <Switch
              on={settings.gitUncommittedGutter}
              onToggle={() => settings.setGitUncommittedGutter(!settings.gitUncommittedGutter)}
              label="Uncommitted change indicators"
            />
          </SettingRow>
          <SettingRow
            label="File history explorer"
            hint="Enable quick file commit history drawer from the editor & command palette"
          >
            <Switch
              on={settings.gitFileHistory}
              onToggle={() => settings.setGitFileHistory(!settings.gitFileHistory)}
              label="File history"
            />
          </SettingRow>
          <SettingRow
            label="Line history tracking"
            hint="Inspect commits that modified the currently selected lines"
          >
            <Switch
              on={settings.gitLineHistory}
              onToggle={() => settings.setGitLineHistory(!settings.gitLineHistory)}
              label="Line history"
            />
          </SettingRow>
          <SettingRow
            label="Previous revision comparison"
            hint="One-click comparison against HEAD~1 or any historical commit"
          >
            <Switch
              on={settings.gitPreviousRevisionCompare}
              onToggle={() =>
                settings.setGitPreviousRevisionCompare(!settings.gitPreviousRevisionCompare)
              }
              label="Previous revision comparison"
            />
          </SettingRow>
          <SettingRow
            label="Branch comparison navigation"
            hint="Compare active branches and jump straight to commits & PRs in Source Control"
          >
            <Switch
              on={settings.gitBranchComparison}
              onToggle={() => settings.setGitBranchComparison(!settings.gitBranchComparison)}
              label="Branch comparison navigation"
            />
          </SettingRow>
        </div>
      </Section>
    </div>
  );
}

const inputStyle: React.CSSProperties = {
  flex: 1,
  minWidth: 0,
  height: 32,
  padding: '0 10px',
  borderRadius: 7,
  border: '1px solid var(--border-subtle)',
  background: 'var(--bg-card)',
  color: 'var(--text-main)',
  fontSize: 'var(--font-2xs)',
  fontFamily: F.sans,
  outline: 'none',
};

function pillStyle(active: boolean): React.CSSProperties {
  return {
    height: 30,
    padding: '0 10px',
    borderRadius: 7,
    border: `1px solid ${active ? 'var(--accent)' : 'var(--border-subtle)'}`,
    background: active ? 'var(--bg-active)' : 'transparent',
    color: active ? 'var(--text-main)' : 'var(--text-dim)',
    fontSize: 'calc(var(--font-3xs) * 0.82)',
    cursor: 'pointer',
  };
}
