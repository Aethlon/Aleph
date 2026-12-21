/// <reference types="vite/client" />
import { describe, expect, it } from 'vitest';
import consoleHtml from '../../remote/remoteConsole.html?raw';
import manifestRaw from '../../remote/remoteManifest.json?raw';
import serviceWorker from '../../remote/remoteServiceWorker.js?raw';
import icon from '../../remote/remoteIcon.svg?raw';

describe('remote mobile console shell', () => {
  const doc = new DOMParser().parseFromString(consoleHtml, 'text/html');

  it('declares an installable standalone PWA', () => {
    const manifest = JSON.parse(manifestRaw) as {
      display: string;
      start_url: string;
      scope: string;
      icons: { src: string; type: string }[];
    };
    expect(manifest.display).toBe('standalone');
    expect(manifest.start_url).toBe('./');
    expect(manifest.scope).toBe('./');
    expect(manifest.icons[0]).toMatchObject({
      src: 'icon.svg',
      type: 'image/svg+xml',
    });

    const href = doc.querySelector('link[rel="manifest"]')?.getAttribute('href');
    expect(href).toBe('manifest.webmanifest');
    expect(doc.querySelector('meta[name="theme-color"]')).not.toBeNull();
    expect(doc.querySelector('link[rel="icon"]')?.getAttribute('href')).toBe('icon.svg');
    expect(icon).toContain('<svg');
  });

  it('is the Remote 2.0 shell: desktop sidebar plus a mobile bottom nav', () => {
    // Phone: Home / Sessions / New bottom nav; desktop: persistent sidebar.
    expect(doc.getElementById('mobile-nav')).not.toBeNull();
    expect(doc.querySelectorAll('#mobile-nav button[data-section]')).toHaveLength(2);
    expect(doc.getElementById('remote-sidebar')).not.toBeNull();
    expect(doc.getElementById('home-view')).not.toBeNull();
    expect(doc.getElementById('conn-chip')).not.toBeNull();
    expect(doc.getElementById('new-session-fab')).not.toBeNull();
    // Management lives in sheets, not tabs.
    expect(doc.getElementById('conn-sheet')).not.toBeNull();
    expect(doc.getElementById('new-session-sheet')).not.toBeNull();
    expect(doc.getElementById('install')).not.toBeNull();
  });

  it('subscribes to the authenticated SSE stream with a polling fallback', () => {
    expect(consoleHtml).toContain('/api/v1/events');
    expect(consoleHtml).toContain("params.push('token=' + encodeURIComponent(token))");
    expect(consoleHtml).toContain('new EventSource');
    expect(consoleHtml).toContain('15000');
    expect(consoleHtml).toContain('scheduleRefresh');
    expect(consoleHtml).toContain('serviceWorker.register');
    expect(consoleHtml).toContain('beforeinstallprompt');
    expect(consoleHtml).toContain('applyView');
  });

  it('supports pre-authenticated gateway mode without a token prompt', () => {
    expect(consoleHtml).toContain("fetch(apiUrl('/api/v1/status'), options)");
    expect(consoleHtml).toContain('var gatewayAuth = false;');
    expect(consoleHtml).toContain('function probeGateway()');
    expect(consoleHtml).toContain('if (!gatewayAuth) headers.authorization');
    expect(consoleHtml).toContain('if (!gatewayAuth) params.push');
    expect(consoleHtml).toContain('if (!gatewayAuth) path += ');
    expect(consoleHtml).toContain('id="token-flow"');
    expect(consoleHtml).toContain('id="gateway-note"');
    expect(consoleHtml).toContain('Pre-authenticated');
    expect(consoleHtml).toContain('data-auth');
  });

  it('keeps the service worker API-live and caches only the shell', () => {
    expect(serviceWorker).toContain("startsWith(API_ROOT)");
    expect(serviceWorker).toContain("new URL('api/', ROOT).pathname");
    expect(serviceWorker).toContain('haru-remote-v7');
  });
});
