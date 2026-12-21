import { describe, expect, it } from 'vitest';
import consoleHtml from '../remoteConsole.html?raw';
import manifestRaw from '../remoteManifest.json?raw';
import serviceWorker from '../remoteServiceWorker.js?raw';
import icon from '../remoteIcon.svg?raw';

describe('remote console: ADE-like mobile shell, session thread and the awake model', () => {
  const doc = new DOMParser().parseFromString(consoleHtml, 'text/html');

  it('is a full dashboard with a dedicated mobile bottom navigation', () => {
    expect(doc.getElementById('mobile-nav')).not.toBeNull();
    expect(doc.getElementById('remote-sidebar')).not.toBeNull();
    expect(doc.getElementById('dashboard-section')).not.toBeNull();
    expect(doc.getElementById('sessions-section')).not.toBeNull();
    expect(doc.getElementById('home-view')?.contains(doc.getElementById('mobile-nav'))).toBe(true);
    expect(doc.getElementById('home-view')).not.toBeNull();
    expect(doc.getElementById('thread-view')).not.toBeNull();
    // The removed management surfaces never come back as primary views.
    for (const id of ['activity', 'agents', 'supervisor', 'more', 'runs', 'queue', 'triggers', 'settings']) {
      expect(doc.querySelector(`section[data-view="${id}"]`)).toBeNull();
    }
  });

  it('shows a machine dashboard with stats, live sessions, projects, queue and activity', () => {
    const dash = doc.getElementById('dashboard-section');
    expect(dash?.querySelector('#stat-running')).not.toBeNull();
    expect(dash?.querySelector('#stat-threads')).not.toBeNull();
    expect(dash?.querySelector('#stat-projects')).not.toBeNull();
    expect(dash?.querySelector('#stat-queue')).not.toBeNull();
    expect(dash?.querySelector('#dash-live-list')).not.toBeNull();
    expect(dash?.querySelector('#dash-projects')).not.toBeNull();
    expect(dash?.querySelector('#dash-queue')).not.toBeNull();
    expect(dash?.querySelector('#dash-activity')).not.toBeNull();
    expect(dash?.querySelector('[data-open-new]')).not.toBeNull();
    // Desktop rail and mobile tab bar both switch between Dashboard and Sessions.
    expect(doc.querySelectorAll('.side-nav-btn[data-section="dashboard"]')).toHaveLength(1);
    expect(doc.querySelectorAll('.mobile-nav-btn[data-section="sessions"]')).toHaveLength(1);
    expect(consoleHtml).toContain('function renderDashboard()');
    expect(consoleHtml).toContain('function applySection(section)');
    expect(consoleHtml).toContain("tryApi('/api/v1/projects')");
    expect(consoleHtml).toContain("tryApi('/api/v1/status')");
    // Desktop layout lives behind the wide breakpoint; mobile keeps the phone column.
    expect(consoleHtml).toContain('@media (min-width: 900px)');
    expect(consoleHtml).toContain('--remote-side-w: 236px');
  });

  it('keeps Home a session rail: wordmark, connection chip, search, grouped list, one action', () => {
    const home = doc.getElementById('home-view');
    // Wordmark with a cobalt dot and a quiet "Remote" suffix.
    expect(home?.querySelector('.wordmark')?.textContent).toBe('Aleph. Remote');
    expect(home?.querySelector('.wordmark-dot')).not.toBeNull();
    expect(home?.querySelector('.brand-mark')).toBeNull();
    expect(home?.querySelector('#conn-chip')?.getAttribute('aria-haspopup')).toBe('dialog');
    expect(home?.querySelector('#session-search')?.getAttribute('placeholder')).toBe('Search sessions');
    expect(home?.querySelector('#threads')?.getAttribute('aria-label')).toBe('Sessions');
    expect(home?.querySelector('#new-session-fab')?.getAttribute('aria-label')).toBe('New session');
    // Install lives in the connection sheet now, not in the header.
    expect(home?.querySelector('#install')).toBeNull();
    // No activity card, no permanent new-run form, no giant pills on Home.
    expect(home?.querySelector('#activity')).toBeNull();
    expect(home?.querySelector('#prompt')).toBeNull();
    expect(home?.querySelector('#start')).toBeNull();
  });

  it('renders the session as a full-screen thread with the composer as the last docked row', () => {
    const thread = doc.getElementById('thread-view');
    expect(thread?.querySelector('#thread-back')).not.toBeNull();
    expect(thread?.querySelector('#thread-title')).not.toBeNull();
    expect(thread?.querySelector('#thread-sub')).not.toBeNull();
    expect(thread?.querySelector('#thread-status')).not.toBeNull();
    expect(thread?.querySelector('#thread-messages')).not.toBeNull();
    expect(thread?.querySelector('#thread-files')).not.toBeNull();
    expect(thread?.querySelector('#thread-context')).not.toBeNull();
    expect(thread?.querySelector('#thread-composer')).not.toBeNull();
    expect(thread?.querySelector('#thread-input')?.getAttribute('enterkeyhint')).toBe('send');
    // No navbar and no floating + inside the session view.
    expect(thread?.querySelector('.tabbar')).toBeNull();
    expect(thread?.querySelector('#new-session-fab')).toBeNull();
    const children = Array.from(thread?.children ?? []);
    expect(children[children.length - 1]?.id).toBe('thread-composer');
    const contextIndex = children.findIndex((child) => child.id === 'thread-context');
    expect(contextIndex).toBe(children.length - 2);
  });

  it('moves connection management into the connection sheet, not tabs', () => {
    const sheet = doc.getElementById('conn-sheet');
    expect(doc.getElementById('conn-chip')).not.toBeNull();
    // One status card instead of a chip repeated in the sheet header.
    expect(sheet?.querySelector('#conn-state')).not.toBeNull();
    expect(sheet?.querySelector('#conn-state-sub')).not.toBeNull();
    // Token first; the machine address is an advanced disclosure.
    expect(sheet?.querySelector('#token')).not.toBeNull();
    expect(sheet?.querySelector('#connect')?.classList.contains('wide')).toBe(true);
    const advanced = sheet?.querySelector('#server-advanced');
    expect(advanced?.tagName).toBe('DETAILS');
    expect(advanced?.hasAttribute('open')).toBe(false);
    expect(sheet?.querySelector('#server-url')).not.toBeNull();
    expect(sheet?.querySelector('#activity-fold')).not.toBeNull();
    expect(sheet?.querySelector('#activity-feed')?.getAttribute('role')).toBe('log');
  });

  it('opens a new session from a tappable folder list with an advanced path fallback', () => {
    const sheet = doc.getElementById('new-session-sheet');
    expect(sheet?.querySelector('#dir-picker')).not.toBeNull();
    const advanced = sheet?.querySelector('#dir-advanced');
    expect(advanced?.tagName).toBe('DETAILS');
    expect(advanced?.hasAttribute('open')).toBe(false);
    expect(sheet?.querySelector('#new-session-dir')).not.toBeNull();
    expect(sheet?.querySelector('#new-session-prompt')).not.toBeNull();
    expect(sheet?.querySelector('#new-session-start')).not.toBeNull();
    // Known folders come from the daemon's thread groups + device memory,
    // with the last-used directory as the default.
    expect(consoleHtml).toContain("var recentKey = 'haru.remote.recentDirs.v1';");
    expect(consoleHtml).toContain('function knownDirs()');
    expect(consoleHtml).toMatch(/add\(store\.get\(dirKey\) \|\| ''\)/);
    expect(consoleHtml).toMatch(/threadsData\.forEach\(function \(t\) \{ add\(t\.project_dir/);
    expect(consoleHtml).toContain('function rememberDir(dir)');
  });

  it('uses the Crew cobalt accent and Warm Sand light accent, not the old green', () => {
    expect(consoleHtml).toContain('--accent: #7C93FF;');
    expect(consoleHtml).toContain('--accent-fill: #3D5AF1;');
    expect(consoleHtml).toContain('--accent: #8A5A2B;');
    expect(consoleHtml).not.toContain('#6FB897');
    expect(consoleHtml).toContain('outline: 2px solid var(--accent)');
    expect(consoleHtml).toContain('background: var(--accent-fill)');
  });

  it('caps the feed, dedupes by SSE id and resumes with Last-Event-ID', () => {
    expect(consoleHtml).toContain('var ACTIVITY_CAP = 100;');
    expect(consoleHtml).toContain('activityRows.length > ACTIVITY_CAP');
    expect(consoleHtml).toContain('if (activityIds[key]) return false;');
    expect(consoleHtml).toContain('last_event_id=');
    expect(consoleHtml).toMatch(/1000 \* Math\.pow\(2/); // backoff
    expect(consoleHtml).toContain("'agent.registered'");
    expect(consoleHtml).toContain("'trigger.fired'");
    expect(consoleHtml).toContain("'ark.run.started'");
    expect(consoleHtml).toContain('15000'); // polling fallback
    expect(consoleHtml).toContain('function scheduleRefresh()');
  });

  it('models online | reconnecting | offline with the asleep copy and gated actions', () => {
    expect(consoleHtml).toContain("connMode = 'online'");
    expect(consoleHtml).toContain("'reconnecting'");
    expect(consoleHtml).toContain("'offline'");
    expect(consoleHtml).toContain('The machine may be asleep - Retry');
    expect(consoleHtml).toContain('function syncActionAvailability()');
    expect(consoleHtml).toContain('data-offline-disabled');
    expect(doc.querySelectorAll('[data-conn-banner]')).toHaveLength(2);
  });

  it('probes /api/v1 before /v1 and keeps the pairing contract', () => {
    expect(consoleHtml).toContain("'/api/v1/status', '/v1/status', '/v1/models'");
    expect(consoleHtml).toContain('authorization:');
    expect(consoleHtml).toContain("history.replaceState(null, '', location.pathname + location.search)");
    expect(consoleHtml).toContain('function applyView(next)');
  });

  it('enters pre-authenticated gateway mode from an unauthenticated status probe', () => {
    // The probe sends no Authorization header and no token query, and keeps
    // the path-isolated tunnel prefix (/t/<id>/api/v1/status).
    expect(consoleHtml).toContain("fetch(apiUrl('/api/v1/status'), options)");
    expect(consoleHtml).toContain("var pathBase = (function () {");
    expect(consoleHtml).toContain("p.lastIndexOf('/remote')");
    expect(consoleHtml).toContain('var gatewayAuth = false;');
    expect(consoleHtml).toContain('function hasAuth()');
    expect(consoleHtml).toContain('if (!gatewayAuth) headers.authorization');
    // SSE omits the token query in gateway mode.
    expect(consoleHtml).toContain('if (!gatewayAuth) path += ');
    expect(consoleHtml).toContain('if (!gatewayAuth) params.push');
    // The token prompt is hidden when gateway-authenticated.
    expect(doc.getElementById('token-flow')).not.toBeNull();
    expect(doc.getElementById('gateway-note')).not.toBeNull();
    expect(consoleHtml).toContain('Pre-authenticated');
    // The token fallback still exists for direct loopback/LAN/CLI use.
    expect(doc.getElementById('token')).not.toBeNull();
    expect(doc.getElementById('connect')).not.toBeNull();
    expect(consoleHtml).toContain("if (token) setConnected(true); else setConnected(false);");
  });

  it('is built for a phone: safe areas, 44px targets, 16px inputs, no zoom or rubber-band', () => {
    const viewport = doc.querySelector('meta[name="viewport"]')?.getAttribute('content') || '';
    expect(viewport).toContain('viewport-fit=cover');
    expect(viewport).toContain('interactive-widget=resizes-content');
    expect(consoleHtml).toContain('env(safe-area-inset-bottom)');
    expect(consoleHtml).toContain('env(safe-area-inset-top)');
    expect(consoleHtml).toContain('min-height: 44px');
    expect(consoleHtml).toContain('font: 16px/1.45 var(--font-sans)');
    expect(consoleHtml).toContain('touch-action: manipulation');
    expect(consoleHtml).toContain('overscroll-behavior: contain');
    expect(consoleHtml).toContain('-webkit-overflow-scrolling: touch');
    expect(consoleHtml).toContain('height: 100dvh');
    expect(consoleHtml).toContain('visualViewport');
    expect(consoleHtml).toContain('display-mode: standalone');
    // Private mode: a blocked localStorage falls back to memory.
    expect(consoleHtml).toContain('__haru_remote_probe__');
  });

  it('keeps every type size readable (nothing under 11px)', () => {
    const sizes = Array.from(consoleHtml.matchAll(/font(?:-size)?:\s*(?:[^;{}]*?\s)?(\d+(?:\.\d+)?)px/g))
      .map((match) => Number(match[1]))
      .filter((value) => Number.isFinite(value));
    expect(sizes.length).toBeGreaterThan(0);
    expect(Math.min(...sizes)).toBeGreaterThanOrEqual(11);
  });

  it('uses the Aleph pixel-A mark as the icon, not the old H', () => {
    expect(doc.querySelector('.brand-mark')).toBeNull();
    expect(consoleHtml).not.toContain('brand-mark');
    expect(icon).toContain('<svg');
    // Crew tile, hairline border, pixel-A glyph and the cobalt dot.
    expect(icon).toContain('fill="#0A0A0B"');
    expect(icon).toContain('fill="#7C93FF"');
    expect(icon).toContain('shape-rendering="crispEdges"');
    expect(icon).not.toContain('<circle');
    expect(icon).not.toContain('M164 142');
  });

  it('waits for the user before reloading on a new version', () => {
    expect(doc.getElementById('sw-notice')).not.toBeNull();
    expect(doc.getElementById('sw-reload')?.textContent).toBe('Reload');
    expect(consoleHtml).toContain("waiting.postMessage({ type: 'SKIP_WAITING' })");
    expect(consoleHtml).toContain('registration.waiting');
    // The update notice is only shown for an installed worker with a controller.
    expect(consoleHtml).toMatch(/worker\.state === 'installed' && navigator\.serviceWorker\.controller/);
    expect(serviceWorker).toContain("event.data.type === 'SKIP_WAITING'");
    // install must not self-activate; a new worker waits for the console.
    const install = serviceWorker.slice(
      serviceWorker.indexOf("addEventListener('install'"),
      serviceWorker.indexOf("addEventListener('activate'"),
    );
    expect(install).not.toMatch(/self\.skipWaiting\(\)/);
  });

  it('keeps the shell-only service worker contract', () => {
    expect(serviceWorker).toContain("startsWith(API_ROOT)");
    expect(serviceWorker).toContain("new URL('../', SCOPE)");
    expect(serviceWorker).toContain('haru-remote-v7');
    expect(serviceWorker).toContain('clients.claim');
    const manifest = JSON.parse(manifestRaw) as { start_url: string; scope: string };
    expect(manifest.start_url).toBe('./');
    expect(manifest.scope).toBe('./');
  });

  it('offers voice input in both prompts through /api/v1/dictate, never a dead button', () => {
    // A mic next to the thread composer and the new-session prompt.
    expect(doc.getElementById('thread-mic')).not.toBeNull();
    expect(doc.getElementById('new-session-mic')).not.toBeNull();
    expect(doc.getElementById('thread-dictation')).not.toBeNull();
    expect(doc.getElementById('new-session-dictation')).not.toBeNull();
    // Records with MediaRecorder, posts WAV, appends - it never auto-sends.
    expect(consoleHtml).toContain("'/api/v1/dictate'");
    expect(consoleHtml).toContain('new MediaRecorder(stream)');
    expect(consoleHtml).toContain("format: 'wav'");
    expect(consoleHtml).toContain('Transcribing…');
    expect(consoleHtml).toContain('function appendText(target, text)');
    // Falls back to the browser engine only when the route has no engine.
    expect(consoleHtml).toContain('window.SpeechRecognition || window.webkitSpeechRecognition');
    expect(consoleHtml).toMatch(/result\.status === 501/);
    expect(consoleHtml).toContain('interimResults = true');
    // Permission/no-mic states are one line, and capability decides visibility.
    expect(consoleHtml).toContain('Microphone permission was denied.');
    expect(consoleHtml).toContain('No microphone was found.');
    expect(consoleHtml).toContain('target.mic.hidden = !available();');
    // Runaway recordings stop with the page.
    expect(consoleHtml).toMatch(/document\.addEventListener\('visibilitychange'/);
    expect(consoleHtml).toMatch(/window\.addEventListener\('pagehide', abort\)/);
    expect(consoleHtml).toContain('var MAX_MS = 120000;');
    // 44px targets on the phone.
    expect(consoleHtml).toMatch(/\.mic-btn \{[^}]*width: 44px/);
  });

  it('renders the execution ledger as one quiet fold above the transcript', () => {
    const thread = doc.getElementById('thread-view');
    const fold = doc.getElementById('thread-ledger');
    expect(fold?.tagName).toBe('DETAILS');
    expect(fold?.hasAttribute('open')).toBe(false);
    expect(fold?.hasAttribute('hidden')).toBe(true);
    expect(thread?.contains(fold ?? null)).toBe(true);
    // Progress is not a message: it never enters the transcript host.
    expect(doc.getElementById('thread-messages')?.contains(fold ?? null)).toBe(false);
    expect(fold?.querySelector('#thread-ledger-count')).not.toBeNull();
    expect(fold?.querySelector('#thread-ledger-meta')).not.toBeNull();
    expect(fold?.querySelector('#thread-ledger-body')).not.toBeNull();
    const children = Array.from(thread?.children ?? []);
    const ledgerIndex = children.findIndex((child) => child.id === 'thread-ledger');
    const scrollIndex = children.findIndex((child) => child.id === 'thread-scroll');
    expect(ledgerIndex).toBeGreaterThan(-1);
    expect(ledgerIndex).toBeLessThan(scrollIndex);
    // Tokens only, and a thumb-sized summary.
    expect(consoleHtml).toMatch(/\.ledger-fold \{[^}]*background: var\(--bg-base\)/);
    expect(consoleHtml).toMatch(/\.ledger-fold > summary \{[^}]*min-height: 44px/);
  });

  it('consumes session.execution_ledger from both SSE streams without a chat notice', () => {
    expect(consoleHtml).toMatch(/SESSION_EVENTS = \[[\s\S]*?'session\.execution_ledger'/);
    expect(consoleHtml).toMatch(/ACTIVITY_NAMED_EVENTS = \[[\s\S]*?'session\.execution_ledger'/);
    const start = consoleHtml.indexOf("if (name === 'session.execution_ledger')");
    expect(start).toBeGreaterThan(-1);
    const handler = consoleHtml.slice(start, consoleHtml.indexOf('return true;', start));
    expect(handler).toContain('ingestLedger(payload)');
    expect(handler).toContain('renderLedger()');
    // Quiet: no notice line and no markup built from the event.
    expect(handler).not.toContain('notice-line');
    expect(handler).not.toContain('innerHTML');
  });

  it('keeps the ledger bounded, latest-per-session, and scoped to the selected session', () => {
    expect(consoleHtml).toContain('var LEDGER_SESSION_CAP = 12;');
    expect(consoleHtml).toContain('var LEDGER_TASK_CAP = 50;');
    expect(consoleHtml).toContain('while (ledgerOrder.length > LEDGER_SESSION_CAP)');
    expect(consoleHtml).toContain('tasks.length < LEDGER_TASK_CAP');
    expect(consoleHtml).toContain('if (seen[key]) continue;');
    expect(consoleHtml).toContain('ledgersBySession[sessionId] = entry;');
    expect(consoleHtml).toContain('existing.at > at');
    expect(consoleHtml).toContain('if (preferred && ledgersBySession[preferred]) return ledgersBySession[preferred];');
    expect(consoleHtml).toMatch(/\(threadData\.session_ids \|\| \[\]\)\.forEach/);
    // Nothing is shown when the selected session has no projection.
    expect(consoleHtml).toContain('fold.hidden = true;');
    expect(consoleHtml).toContain('fold.open = false;');
  });

  it('keeps a diagram fence readable instead of dumping its JSON', () => {
    expect(consoleHtml).toContain('function diagramFromText(text)');
    expect(consoleHtml).toContain('function summarizeDiagram(value, depth)');
    expect(consoleHtml).toContain('function diagramCardHtml(info)');
    expect(consoleHtml).toContain('messageTextHtml(message.content)');
    expect(consoleHtml).toContain('.diagram-card {');
    expect(consoleHtml).toContain('Open the desktop app to view');
  });

  it('names the two task states, tones them, and escapes every payload string it renders', () => {
    // The projection only carries open and accepted tasks.
    expect(consoleHtml).toContain("s === 'open' || s === 'accepted'");
    expect(consoleHtml).toContain("if (status === 'open') return 'info';");
    expect(consoleHtml).toContain("if (status === 'accepted') return 'ok';");
    // Accepted is terminal: it names its outcome in words, in the ok tone.
    expect(consoleHtml).toContain('.ledger-row[data-status="accepted"] .ledger-status');
    const rowBuilder = consoleHtml.slice(
      consoleHtml.indexOf('function ledgerRowHtml'),
      consoleHtml.indexOf('function renderLedger'),
    );
    expect(rowBuilder).toContain('<span class="ledger-status">\' + esc(task.status) + \'</span>');
    expect(rowBuilder).toContain('<span class="sr-only">open</span>');
    expect(rowBuilder).toContain('esc(task.title)');
    expect(rowBuilder).toContain('esc(task.status)');
    expect(rowBuilder).toContain('shortCount(task.failures)');
    // No raw payload field is concatenated into the row markup.
    expect(rowBuilder).not.toMatch(/\+ task\.(title|status|id)\b/);
    // The retired states are gone, not merely unused.
    for (const state of ['succeeded', 'superseded', 'invalidated']) {
      expect(consoleHtml).not.toContain(`data-status="${state}"`);
    }
    // The ledger lives outside the voice-input module.
    const dictation = consoleHtml.slice(
      consoleHtml.indexOf('var Dictation = (function () {'),
      consoleHtml.indexOf('Dictation.init();'),
    );
    expect(dictation).not.toMatch(/ledger/i);
  });
});
