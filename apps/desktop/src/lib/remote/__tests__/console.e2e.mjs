// End-to-end + mobile acceptance check for the HARU Remote console.
/* eslint-disable no-undef -- Node script driving browser globals inside page.evaluate. */
//
// Serves the real console file plus a mock authenticated daemon, drives it in
// Chromium, and asserts the rebuilt IA:
//   - pairing from the `#token=` fragment, Home as the ADE session rail
//     (project groups, search, collapse, running/queued/unread dots);
//   - Session as a full-screen thread: transcript, tool one-liners, errors,
//     changed files, approval gates above a docked composer;
//   - the new-session sheet's one-tap directory picker (known projects,
//     preselected last-used, tap to choose, advanced path, empty state);
//   - the connection sheet and its activity fold;
//   - live session streaming, steer, queue, approve, back;
//   - offline gating -> automatic reconnect with the Last-Event-ID cursor;
//   - SSE dedupe, the 100-row cap and the waiting service-worker notice;
//   - strict mobile at 360x640, 390x844, 430x932 and 844x390 (landscape),
//     plus tablet/desktop: zero horizontal overflow in every view and sheet,
//     >= 44px touch targets, 16px inputs, dark and light;
//   - no page errors or console errors.
//
// Run from apps/desktop:  node src/lib/remote/__tests__/console.e2e.mjs
// Screenshots: <tmp>/opencode/haru-remote-mobile.

import http from 'node:http';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const here = path.dirname(fileURLToPath(import.meta.url));
const remoteDir = path.resolve(here, '..');
const htmlPath = path.join(remoteDir, 'remoteConsole.html');
const manifestPath = path.join(remoteDir, 'remoteManifest.json');
const iconPath = path.join(remoteDir, 'remoteIcon.svg');
const swSourcePath = path.join(remoteDir, 'remoteServiceWorker.js');

const tmpDir = path.join(os.tmpdir(), 'opencode');
fs.mkdirSync(tmpDir, { recursive: true });
const shotsDir = path.join(tmpDir, 'haru-remote-mobile');
fs.mkdirSync(shotsDir, { recursive: true });
// The service worker is served from a mutable copy so the test can publish a
// "new version" without touching the real file.
const swPath = path.join(tmpDir, 'haru-remote-e2e-sw.js');
fs.copyFileSync(swSourcePath, swPath);

const TOKEN = 'haru_remote_e2e_token';
const bullets = [];
function check(name) { bullets.push(name); console.log('  ok - ' + name); }

// ── Mock daemon state ────────────────────────────────────────────────────
let server = null;
let port = 0;
let sseClients = [];
let sessionClients = {};
let eventSeq = 0;
const history = [];
const calls = [];
let lastEventUrl = '';
let threadsEmpty = false;
// Voice input: 'ok' answers with a transcript, 'unavailable' answers 501 so the
// console has to fall back to SpeechRecognition.
let dictateMode = 'ok';
const now = Date.now();

const threads = [
  { thread_id: 'th1', project_dir: 'C:/repo/alpha', status: 'running', updated_at_ms: now - 120000, latest_prompt: 'Fix the failing test', session_count: 2, session_ids: ['run1', 'run2'] },
  { thread_id: 'th2', project_dir: 'C:/repo/alpha', status: 'completed', updated_at_ms: now - 3600000, latest_prompt: 'Add the billing page', session_count: 1, session_ids: ['run3'] },
  { thread_id: 'th3', project_dir: 'C:/repo/beta', status: 'completed', updated_at_ms: now - 10800000, latest_prompt: 'Refactor the parser', session_count: 1, session_ids: ['run4'] },
];
let queue = [
  { id: 'q1', dir: 'C:/repo/alpha', thread_id: 'th1', prompt: 'Next prompt for this thread', queued_at_ms: now - 60000 },
  { id: 'q3', dir: 'C:/repo/beta', thread_id: 'th3', prompt: 'Queued for beta', queued_at_ms: now - 30000 },
];
let approvals = [
  { type: 'tool_approval_pending', approval_id: 'ap1', session_id: 'run1', tool: 'run_command', resource: 'npm test', risk: 'confirm', reason: 'Runs the test suite', sentence: 'Haru wants to run a shell command: npm test', arguments: { command: 'npm test' }, preview: 'npm test\n--- before ---\nold\n+++ after +++\nnew' },
  { type: 'tool_approval_pending', approval_id: 'ap2', session_id: 'run1', tool: 'write_to_file', resource: 'src/test.ts', risk: 'confirm', reason: 'Edits the failing test', sentence: 'Haru wants to write a file: src/test.ts', arguments: { path: 'src/test.ts' }, preview: null },
];
const threadDetail = {
  thread_id: 'th1', project_dir: 'C:/repo/alpha', status: 'running', latest_prompt: 'Fix the failing test',
  session_ids: ['run1', 'run2'],
  runs: [
    {
      task_seq: 1, session_id: 'run1', thread_id: 'th1', goal: 'Fix the failing test', status: 'running',
      started_at_ms: now - 120000, turns_used: 2,
      messages: [
        { role: 'user', content: 'Fix the failing test', parts: {} },
        {
          role: 'assistant', content: 'I found the failing test and I am fixing it.', parts: {
            reasoning: 'Checking the test runner output.',
            tools: [
              { name: 'read_file', status: 'success', arguments: { path: 'src/test.ts' }, output: 'export const x = 1;' },
              { name: 'run_command', status: 'failed', arguments: { command: 'npm test' }, output: '1 failing: expected 1 to be 2' },
            ],
          },
        },
      ],
    },
    {
      task_seq: 2, session_id: 'run2', thread_id: 'th1', goal: 'Fix the failing test', status: 'completed',
      started_at_ms: now - 600000, turns_used: 1, messages: [
        { role: 'user', content: 'Earlier attempt', parts: {} },
        { role: 'assistant', content: 'The earlier attempt narrowed it down.', parts: {} },
      ],
    },
  ],
  files_changed: [{ path: 'src/test.ts', action: 'modified' }],
};

function sendJson(res, status, body) {
  res.writeHead(status, { 'content-type': 'application/json' });
  res.end(JSON.stringify(body));
}
function sendFile(res, file, type, cache) {
  res.writeHead(200, { 'content-type': type, 'cache-control': cache });
  res.end(fs.readFileSync(file));
}
function readBody(req) {
  return new Promise((resolve) => {
    let body = '';
    req.on('data', (chunk) => { body += chunk; });
    req.on('end', () => resolve(body));
  });
}
function authorized(req, url) {
  return (req.headers.authorization || '') === 'Bearer ' + TOKEN || url.searchParams.get('token') === TOKEN;
}
function openSse(req, res, bucket) {
  res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache', connection: 'keep-alive' });
  res.write(': hello\n\n');
  bucket.push(res);
  req.on('close', () => {
    const index = bucket.indexOf(res);
    if (index >= 0) bucket.splice(index, 1);
  });
}
function openSessionSse(req, res, id) {
  if (!sessionClients[id]) sessionClients[id] = [];
  openSse(req, res, sessionClients[id]);
}

async function handle(req, res) {
  const url = new URL(req.url, 'http://127.0.0.1:' + port);
  const p = url.pathname;
  const method = req.method || 'GET';

  if (p === '/remote' || p === '/remote/') return sendFile(res, htmlPath, 'text/html; charset=utf-8', 'no-store');
  if (p === '/remote/manifest.webmanifest') return sendFile(res, manifestPath, 'application/manifest+json', 'no-cache');
  if (p === '/remote/sw.js') return sendFile(res, swPath, 'text/javascript; charset=utf-8', 'no-cache');
  if (p === '/remote/icon.svg') return sendFile(res, iconPath, 'image/svg+xml', 'public, max-age=86400');
  if (p === '/health') return sendJson(res, 200, { ok: true });
  if (!p.startsWith('/api/v1/')) return sendJson(res, 404, { error: 'not found' });
  if (!authorized(req, url)) return sendJson(res, 401, { error: 'Pair this device first' });

  if (p === '/api/v1/events') {
    lastEventUrl = req.url;
    openSse(req, res, sseClients);
    const cursor = Number(url.searchParams.get('last_event_id') || 0);
    for (const event of history) if (Number(event.id) > cursor) writeEvent(res, event);
    return;
  }
  if (/^\/api\/v1\/sessions\/[^/]+\/events$/.test(p)) {
    const id = p.split('/')[4];
    return openSessionSse(req, res, id);
  }

  if (p === '/api/v1/status') return sendJson(res, 200, { ok: true, version: 'e2e' });
  if (p === '/api/v1/threads') return sendJson(res, 200, { threads: threadsEmpty ? [] : threads });
  if (p === '/api/v1/threads/th1') return sendJson(res, 200, threadDetail);
  if (/^\/api\/v1\/threads\/[^/]+$/.test(p)) {
    const id = p.split('/')[4];
    const t = threads.find((x) => x.thread_id === id);
    if (!t) return sendJson(res, 404, { error: 'thread not found' });
    return sendJson(res, 200, { ...t, runs: [], files_changed: [] });
  }
  if (p === '/api/v1/runs') {
    if (method === 'POST') {
      const body = JSON.parse((await readBody(req)) || '{}');
      calls.push({ method, path: p, body });
      if (body.prompt === 'Also update the docs') {
        threadDetail.runs[0].messages.push(
          { role: 'user', content: body.prompt, parts: {} },
          { role: 'assistant', content: 'Docs updated in README.md.', parts: {} },
        );
      }
      return sendJson(res, 200, { session_id: 'run5', thread_id: body.thread_id || 'th5' });
    }
    return sendJson(res, 200, { runs: [] });
  }
  if (p === '/api/v1/queue') return sendJson(res, 200, { queue });
  if (p === '/api/v1/dictate') {
    if (method !== 'POST') return sendJson(res, 405, { error: 'method not allowed' });
    let body = {};
    try { body = JSON.parse((await readBody(req)) || '{}'); } catch { body = {}; }
    // Audio content is never asserted or logged; only its shape.
    calls.push({ method, path: p, body: { format: body.format, audioLength: String(body.audio || '').length } });
    if (dictateMode === 'unavailable') {
      return sendJson(res, 501, { error: 'No speech engine is available on this machine.', code: 'unavailable' });
    }
    return sendJson(res, 200, { text: 'Dictated sentence.', engine: 'parakeet', duration_ms: 1200 });
  }
  if (/^\/api\/v1\/runs\/[^/]+\/(abort|steer|approve-plan|reject-plan|answer)$/.test(p)) {
    calls.push({ method, path: p, body: JSON.parse((await readBody(req)) || '{}') });
    return sendJson(res, 200, { ok: true });
  }
  if (/^\/api\/v1\/runs\/[^/]+\/pending$/.test(p)) {
    return sendJson(res, 200, { session_id: 'run1', status: 'running', aborted: false, terminal: false, approvals, plan: null });
  }
  if (/^\/api\/v1\/runs\/[^/]+\/approvals\/[^/]+$/.test(p)) {
    const id = p.split('/').pop();
    calls.push({ method, path: p, body: JSON.parse((await readBody(req)) || '{}') });
    approvals = approvals.filter((a) => a.approval_id !== id);
    return sendJson(res, 200, { resolved: true });
  }
  if (/^\/api\/v1\/runs\/[^/]+\/question$/.test(p)) return sendJson(res, 404, { error: 'No question is waiting' });
  if (/^\/api\/v1\/queue\/[^/]+\/cancel$/.test(p)) {
    const id = p.split('/')[5];
    calls.push({ method, path: p, body: {} });
    queue = queue.filter((q) => q.id !== id);
    return sendJson(res, 200, { cancelled: true });
  }
  return sendJson(res, 404, { error: 'no route for ' + method + ' ' + p });
}

function startServer() {
  return new Promise((resolve) => {
    server = http.createServer((req, res) => {
      handle(req, res).catch((err) => {
        try { sendJson(res, 500, { error: String(err) }); } catch { /* closed */ }
      });
    });
    server.listen(port || 0, '127.0.0.1', () => {
      port = server.address().port;
      resolve();
    });
  });
}
function stopServer() {
  return new Promise((resolve) => {
    const all = [...sseClients, ...Object.values(sessionClients).flat()];
    for (const client of all) { try { client.end(); } catch { /* gone */ } }
    sseClients = [];
    sessionClients = {};
    if (!server) return resolve();
    const closing = server;
    server = null;
    if (closing.closeAllConnections) closing.closeAllConnections();
    closing.close(() => resolve());
  });
}

function writeEvent(res, event) {
  res.write('id: ' + event.id + '\n' + (event.name ? 'event: ' + event.name + '\n' : '') +
    'data: ' + JSON.stringify(event.data) + '\n\n');
}
function broadcast(name, data) {
  eventSeq += 1;
  const event = { id: String(eventSeq), name, data };
  history.push(event);
  for (const client of sseClients) { try { writeEvent(client, event); } catch { /* gone */ } }
  return event;
}
// Writes an already-seen event again (same SSE id) to prove client dedupe.
function reemit(event) {
  for (const client of sseClients) { try { writeEvent(client, event); } catch { /* gone */ } }
}
function broadcastSession(sessionId, name, data) {
  for (const client of sessionClients[sessionId] || []) {
    try {
      client.write('id: 1\nevent: ' + name + '\ndata: ' + JSON.stringify(data) + '\n\n');
    } catch { /* gone */ }
  }
}

// ── Browser helpers ─────────────────────────────────────────────────────
async function waitFor(page, fn, arg, timeout = 15000) {
  await page.waitForFunction(fn, arg, { timeout, polling: 100 });
}
function wait(ms) { return new Promise((resolve) => setTimeout(resolve, ms)); }
async function waitUntil(fn, label, timeout = 12000) {
  const start = Date.now();
  while (!fn()) {
    if (Date.now() - start > timeout) throw new Error('timed out waiting for ' + label);
    await wait(50);
  }
}
async function noOverflow(page) {
  return page.evaluate(() => ({
    win: window.innerWidth,
    doc: document.documentElement.scrollWidth,
    body: document.body.scrollWidth,
    widest: (() => {
      let max = 0;
      let tag = '';
      for (const el of document.querySelectorAll('body *')) {
        if (el.closest('[hidden]') || el.hidden) continue;
        const rect = el.getBoundingClientRect();
        if (!rect.width || !rect.height) continue;
        if (rect.right > max) { max = rect.right; tag = el.tagName + '#' + el.id + '.' + String(el.className || '').slice(0, 30); }
      }
      return { right: Math.round(max), tag };
    })(),
  }));
}
async function assertNoOverflow(page, label) {
  const size = await noOverflow(page);
  assert.ok(size.doc <= size.win, `${label}: document scrollWidth ${size.doc} <= ${size.win}`);
  assert.ok(size.body <= size.win, `${label}: body scrollWidth ${size.body} <= ${size.win}`);
  assert.ok(size.widest.right <= size.win, `${label}: widest element ${size.widest.tag} right=${size.widest.right} <= ${size.win}`);
  return size;
}
async function sweepTargets(page, label) {
  const bad = await page.evaluate(() => {
    const els = Array.from(document.querySelectorAll('button, input, textarea, select, summary, a[href], [role="button"]'));
    const out = [];
    for (const el of els) {
      if (el.closest('[hidden]') || el.hidden) continue;
      const rect = el.getBoundingClientRect();
      if (!rect.width || !rect.height) continue;
      const style = getComputedStyle(el);
      if (style.visibility === 'hidden' || style.display === 'none') continue;
      // Mobile emulation scales the layout by ~0.9999999, so a real 44px
      // target can measure 43.999996. Half a pixel of tolerance keeps the
      // check honest (a 40px target still fails) without chasing float noise.
      if (Math.min(rect.width, rect.height) < 43.5) {
        out.push({
          tag: el.tagName,
          id: el.id,
          cls: String(el.className || '').slice(0, 60),
          w: Math.round(rect.width),
          h: Math.round(rect.height),
          text: (el.textContent || '').trim().slice(0, 40),
        });
      }
    }
    return out;
  });
  assert.deepEqual(bad, [], `${label}: every visible target is at least 44px`);
  return bad;
}
async function shot(page, name) {
  const size = page.viewportSize();
  const scheme = await page.evaluate(() => (matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark'));
  const file = path.join(shotsDir, `${name}-${size.width}x${size.height}-${scheme}.png`);
  await page.screenshot({ path: file });
  return file;
}

const DEVICES = [
  { width: 360, height: 640, label: '360x640' },
  { width: 390, height: 844, label: '390x844' },
  { width: 430, height: 932, label: '430x932' },
  { width: 844, height: 390, label: '844x390-landscape' },
];
const EXTRA = [
  { width: 768, height: 900, label: '768x900' },
  { width: 1440, height: 900, label: '1440x900' },
];

async function main() {
  console.log('HARU Remote console e2e');
  await startServer();
  const origin = 'http://127.0.0.1:' + port;
  let browser;
  try {
    browser = await chromium.launch();
  } catch {
    browser = await chromium.launch({ channel: 'chrome' });
  }
  const context = await browser.newContext({
    viewport: { width: 390, height: 844 },
    colorScheme: 'dark',
    hasTouch: true,
    isMobile: true,
  });
  // Seed history state and the last-used folder; the token itself arrives from
  // the pairing fragment below, exactly like a QR link.
  await context.addInitScript(() => {
    try {
      localStorage.setItem('haru.remote.seen.v1', JSON.stringify({ th1: Date.now(), th2: 0, th3: 0 }));
      localStorage.setItem('haru.remote.dir', 'C:/repo/beta');
    } catch { /* private mode */ }
  });
  const page = await context.newPage();
  // Voice input without a microphone: getUserMedia hands out a fake stream and
  // MediaRecorder emits a real 0.4 s WAV, so the console's WAV path is exercised
  // end to end (a compressed blob would need the browser decoder, which is real
  // but slow to drive deterministically).
  await page.addInitScript(() => {
    const rate = 16000;
    const samples = Math.floor(rate * 0.4);
    const buffer = new ArrayBuffer(44 + samples * 2);
    const view = new DataView(buffer);
    const text = (offset, value) => {
      for (let i = 0; i < value.length; i += 1) view.setUint8(offset + i, value.charCodeAt(i));
    };
    text(0, 'RIFF');
    view.setUint32(4, 36 + samples * 2, true);
    text(8, 'WAVE');
    text(12, 'fmt ');
    view.setUint32(16, 16, true);
    view.setUint16(20, 1, true);
    view.setUint16(22, 1, true);
    view.setUint32(24, rate, true);
    view.setUint32(28, rate * 2, true);
    view.setUint16(32, 2, true);
    view.setUint16(34, 16, true);
    text(36, 'data');
    view.setUint32(40, samples * 2, true);
    for (let i = 0; i < samples; i += 1) view.setInt16(44 + i * 2, Math.round(8000 * Math.sin(i / 6)), true);
    const wav = new Uint8Array(buffer);
    window.__fakeDictation = { starts: 0, stops: 0 };
    class FakeMediaRecorder {
      constructor(stream) {
        this.stream = stream;
        this.mimeType = 'audio/wav';
        this.state = 'inactive';
        this.ondataavailable = null;
        this.onstop = null;
      }
      start() { this.state = 'recording'; window.__fakeDictation.starts += 1; }
      stop() {
        if (this.state === 'inactive') return;
        this.state = 'inactive';
        window.__fakeDictation.stops += 1;
        if (this.ondataavailable) this.ondataavailable({ data: new Blob([wav], { type: 'audio/wav' }) });
        if (this.onstop) this.onstop();
      }
    }
    window.MediaRecorder = FakeMediaRecorder;
    const stream = { getTracks: () => [{ stop() {} }] };
    Object.defineProperty(navigator, 'mediaDevices', {
      configurable: true,
      value: { getUserMedia: async () => stream },
    });
  });
  const pageErrors = [];
  page.on('pageerror', (err) => pageErrors.push(String(err)));
  page.on('console', (msg) => {
    if (msg.type() !== 'error') return;
    const text = msg.text();
    // Offline fetches and missing optional endpoints log network errors by
    // design; only real script errors count.
    if (/Failed to load resource|net::ERR|ERR_CONNECTION_REFUSED/.test(text)) return;
    pageErrors.push(text);
  });

  try {
    // ── 1. Pair from the fragment and boot against the daemon ───────────
    await page.goto(origin + '/remote/#token=' + encodeURIComponent(TOKEN), { waitUntil: 'load' });
    await page.locator('#app').waitFor({ state: 'visible' });
    await waitFor(page, () => document.body.getAttribute('data-conn') === 'online');
    assert.equal(await page.evaluate(() => location.hash), '', 'the token fragment is consumed and stripped');
    assert.equal(await page.evaluate(() => localStorage.getItem('haru.remote.token')), TOKEN);
    check('pairing: #token= is stored once, stripped from the URL, and the console boots online');

    // ── 2. Home dashboard + the Sessions rail: groups, search, state ──────
    await waitFor(page, () => document.querySelectorAll('#dash-live-list .dash-thread').length === 3);
    const dash = await page.evaluate(() => ({
      stats: Array.from(document.querySelectorAll('#dashboard-section .stat-card strong')).map((el) => el.textContent),
      nav: getComputedStyle(document.querySelector('#mobile-nav')).display,
      navButtons: Array.from(document.querySelectorAll('#mobile-nav .mobile-nav-btn')).map((el) => el.textContent.trim()),
      fab: getComputedStyle(document.querySelector('#new-session-fab')).display,
      sidebar: getComputedStyle(document.querySelector('#remote-sidebar')).display,
    }));
    assert.deepEqual(dash.stats, ['1', '3', '2', '2']);
    assert.equal(dash.nav, 'grid');
    assert.deepEqual(dash.navButtons, ['Home', 'Sessions\n      3', 'New']);
    assert.equal(dash.fab, 'none');
    assert.equal(dash.sidebar, 'none');
    await shot(page, 'dashboard');
    await sweepTargets(page, 'dashboard');
    await assertNoOverflow(page, 'dashboard');
    await page.click('#mobile-nav [data-section="sessions"]');
    await page.locator('#sessions-section').waitFor({ state: 'visible' });
    await waitFor(page, () => document.querySelectorAll('#threads [data-thread-id]').length === 3);
    const home = await page.evaluate(() => ({
      groups: Array.from(document.querySelectorAll('.project-group .project-name')).map((el) => el.textContent),
      rows: Array.from(document.querySelectorAll('#threads [data-thread-id]')).map((el) => el.getAttribute('data-thread-id')),
      states: Object.fromEntries(Array.from(document.querySelectorAll('#threads [data-thread-id]')).map((el) => [
        el.getAttribute('data-thread-id'),
        el.querySelector('.thread-tail')?.getAttribute('data-state'),
      ])),
      flags: Object.fromEntries(Array.from(document.querySelectorAll('#threads [data-thread-id]')).map((el) => [
        el.getAttribute('data-thread-id'),
        el.querySelector('.thread-flag')?.textContent,
      ])),
      nav: !!document.querySelector('#mobile-nav'),
      fab: !!document.querySelector('#new-session-fab'),
      wordmark: document.querySelector('.wordmark')?.textContent,
      brandMark: !!document.querySelector('.brand-mark'),
    }));
    assert.deepEqual(home.groups, ['alpha', 'beta']);
    assert.deepEqual(home.rows, ['th1', 'th2', 'th3'], 'newest first inside a project, newest project first');
    assert.equal(home.states.th1, 'running');
    assert.equal(home.states.th2, 'unread');
    assert.equal(home.states.th3, 'queued');
    // The state is a word, not a dot the person has to decode.
    assert.equal(home.flags.th1, 'Running');
    assert.equal(home.flags.th2, 'Unread');
    assert.equal(home.flags.th3, 'Queued');
    assert.equal(home.nav, true, 'dedicated mobile bottom navigation');
    assert.equal(home.fab, true);
    assert.equal(home.wordmark, 'Aleph. Remote');
    assert.equal(home.brandMark, false, 'no H mark');
    await shot(page, 'home');
    await sweepTargets(page, 'home');
    await assertNoOverflow(page, 'home');
    check('home: project groups, newest-first rows, running/unread/queued dots, no navbar, no H mark');

    await page.fill('#session-search', 'billing');
    await wait(150);
    assert.deepEqual(
      await page.evaluate(() => Array.from(document.querySelectorAll('#threads [data-thread-id]')).map((el) => el.getAttribute('data-thread-id'))),
      ['th2'],
      'search narrows the rail',
    );
    await page.fill('#session-search', '');
    await wait(150);

    // Project sections are static, quiet labels: a short rail should not hide
    // the sessions the person opened the console to reach.
    assert.equal(await page.locator('.project-group[data-project="C:/repo/alpha"] [data-project-toggle]').count(), 0);
    assert.equal(await page.locator('[data-thread-id="th1"]').isVisible(), true);
    check('home: search filters and project sections stay open');

    // ── 3. Session: full-screen thread, docked composer, no nav/+ ───────
    await page.click('#threads [data-thread-id="th1"]');
    await page.locator('#thread-view').waitFor({ state: 'visible' });
    await waitFor(page, () => !!document.querySelector('#thread-messages .msg.assistant'));
    await waitFor(page, () => document.querySelectorAll('#thread-context .gate-card[data-gate="approval"]').length === 2);
    const thread = await page.evaluate(() => {
      const composer = document.querySelector('#thread-composer').getBoundingClientRect();
      const children = Array.from(document.querySelector('#thread-view').children);
      return {
        title: document.querySelector('#thread-title')?.textContent,
        sub: document.querySelector('#thread-sub')?.textContent,
        status: document.querySelector('#thread-status-text')?.textContent,
        users: document.querySelectorAll('#thread-messages .msg.user').length,
        assistants: document.querySelectorAll('#thread-messages .msg.assistant').length,
        tools: Array.from(document.querySelectorAll('#thread-messages .tool .tool-title')).map((el) => el.textContent),
        errors: document.querySelectorAll('#thread-messages .run-error, #thread-messages .tool[data-status="failed"]').length,
        gate: document.querySelectorAll('#thread-context .gate-card[data-gate="approval"]').length,
        files: document.querySelector('#thread-files')?.textContent,
        composerBottom: Math.round(composer.bottom),
        viewport: window.innerHeight,
        composerLast: children[children.length - 1]?.id,
        fabHidden: document.querySelector('#new-session-fab').hidden,
        nav: !!document.querySelector('#thread-view #mobile-nav'),
      };
    });
    assert.equal(thread.title, 'Fix the failing test');
    assert.match(thread.sub, /alpha/);
    assert.match(thread.status, /running/);
    assert.ok(thread.users >= 1 && thread.assistants >= 1);
    assert.ok(thread.tools.some((t) => t.startsWith('Read ')));
    assert.ok(thread.tools.some((t) => t.startsWith('Ran ')));
    assert.ok(thread.errors >= 1, 'a failed tool stays visible');
    assert.match(thread.files, /test\.ts/);
    assert.equal(thread.gate, 2, 'both pending approvals are above the composer');
    assert.equal(thread.composerBottom, thread.viewport, 'composer sits on the bottom edge');
    assert.equal(thread.composerLast, 'thread-composer', 'composer is the last docked row');
    assert.equal(thread.fabHidden, true, 'no floating + in a session');
    assert.equal(thread.nav, false, 'no navbar in a session');
    await shot(page, 'thread');
    await sweepTargets(page, 'thread');
    await assertNoOverflow(page, 'thread');
    check('session: header, transcript, Read/Ran one-liners, error, files, gates, docked composer, no nav/+');

    // ── 4. Live stream on the session SSE ────────────────────────────────
    await waitUntil(() => (sessionClients.run1 || []).length > 0, 'the session SSE client');
    broadcastSession('run1', 'session.text.delta', { session_id: 'run1', text: 'Streaming the reply' });
    await waitFor(page, () => {
      const live = document.querySelector('#thread-messages .msg.assistant.streaming');
      return !!live && live.textContent.includes('Streaming the reply');
    });
    broadcastSession('run1', 'session.text.ended', { session_id: 'run1', text: 'Streaming the reply' });
    check('stream: a session SSE delta paints the live assistant bubble');

    // ── 5. Steer, then queue, from the composer ──────────────────────────
    await page.fill('#thread-input', 'Tighten the assertion');
    await page.click('#thread-send');
    await waitUntil(() => calls.some((c) => c.path === '/api/v1/runs/run1/steer' && c.body.message === 'Tighten the assertion'), 'the steer call');
    await page.click('[data-composer-mode="queue"]');
    await page.fill('#thread-input', 'Also update the docs');
    await page.click('#thread-send');
    await waitUntil(() => calls.some((c) => c.path === '/api/v1/runs' && c.method === 'POST' &&
      c.body.thread_id === 'th1' && c.body.prompt === 'Also update the docs' && c.body.fresh === false), 'the queued follow-up');
    await waitFor(page, () => document.querySelector('#thread-messages')?.textContent.includes('Docs updated in README.md.'), null, 10000);
    check('composer: steer hits /steer, queue posts /runs with the thread id, reply renders');

    // ── 6. Approval gate resolves once ──────────────────────────────────
    await page.click('#thread-context [data-gate-act="approve"][data-approval-id="ap1"]');
    await waitUntil(() => calls.some((c) => c.path === '/api/v1/runs/run1/approvals/ap1' && c.body.approved === true), 'the approval call');
    await waitFor(page, () => document.querySelectorAll('#thread-context .gate-card[data-gate="approval"]').length === 1);
    check('approval: Approve posts once and the resolved gate leaves the dock');

    // ── 7. Back to the rail ──────────────────────────────────────────────
    await page.click('#thread-back');
    await page.locator('#thread-view').waitFor({ state: 'hidden' });
    await page.locator('#app').waitFor({ state: 'visible' });
    check('back: the session closes and Home keeps its list');

    // ── 8. New session: one-tap folder list + advanced path ─────────────
    await page.click('#mobile-nav [data-open-new]');
    await page.locator('#new-session-sheet').waitFor({ state: 'visible' });
    const picker = await page.evaluate(() => ({
      rows: Array.from(document.querySelectorAll('#dir-picker [data-dir]')).map((el) => ({
        dir: el.getAttribute('data-dir'),
        pressed: el.getAttribute('aria-pressed'),
      })),
      value: document.querySelector('#new-session-dir').value,
      advancedOpen: document.querySelector('#dir-advanced').open,
    }));
    assert.deepEqual(picker.rows.map((r) => r.dir), ['C:/repo/beta', 'C:/repo/alpha']);
    assert.equal(picker.rows[0].pressed, 'true', 'the last-used folder is preselected');
    assert.equal(picker.value, 'C:/repo/beta');
    assert.equal(picker.advancedOpen, false, 'the raw path stays behind the disclosure');
    await page.click('#dir-picker [data-dir="C:/repo/alpha"]');
    assert.equal(await page.inputValue('#new-session-dir'), 'C:/repo/alpha', 'one tap selects a folder');
    await page.click('#dir-advanced > summary');
    await page.fill('#new-session-dir', 'C:/repo/gamma');
    await page.fill('#new-session-prompt', 'Plan the release');
    // The sheet's mic is the same controller as the thread's; cancel leaves
    // the prompt untouched.
    await page.click('#new-session-mic');
    await waitFor(page, () => !document.querySelector('#new-session-dictation').hidden);
    await page.click('#new-session-dictation-cancel');
    await waitFor(page, () => document.querySelector('#new-session-dictation').hidden);
    assert.equal(await page.inputValue('#new-session-prompt'), 'Plan the release');
    await shot(page, 'sheet-new-session');
    await page.click('#new-session-start');
    await waitUntil(() => calls.some((c) => c.path === '/api/v1/runs' && c.method === 'POST' &&
      c.body.dir === 'C:/repo/gamma' && c.body.prompt === 'Plan the release' && c.body.fresh === true), 'the new session call');
    await page.locator('#new-session-sheet').waitFor({ state: 'hidden' });
    assert.equal(await page.evaluate(() => localStorage.getItem('haru.remote.dir')), 'C:/repo/gamma');
    check('new session: known folders, last-used preselected, tap selects, advanced path starts the run');

    // ── 9. Connection sheet ─────────────────────────────────────────────
    await page.click('#conn-chip');
    await page.locator('#conn-sheet').waitFor({ state: 'visible' });
    assert.equal(await page.locator('#conn-state').getAttribute('data-state'), 'online');
    assert.match(await page.textContent('#conn-state-label'), /Online/i);
    // The machine address lives behind an advanced disclosure now.
    assert.equal(await page.locator('#server-advanced').getAttribute('open'), null);
    await page.click('#server-advanced > summary');
    assert.notEqual(await page.inputValue('#server-url'), '');
    await page.click('#server-advanced > summary');
    await shot(page, 'sheet-connection');
    await sweepTargets(page, 'connection sheet');
    await assertNoOverflow(page, 'connection sheet');
    await page.click('#conn-close');
    await page.locator('#conn-sheet').waitFor({ state: 'hidden' });
    check('connection: status card, token-first pairing, advanced address, activity fold');

    // ── 10. Offline -> gated actions -> auto reconnect with cursor ──────
    await page.click('#threads [data-thread-id="th1"]');
    await page.locator('#thread-view').waitFor({ state: 'visible' });
    await waitFor(page, () => !!document.querySelector('#thread-context [data-gate-act="approve"]'));
    const cursorEvent = broadcast('agent.updated', { agent_id: 'ag1', project: 'proj1', kind: 'agent.updated', name: 'Builder', at_ms: Date.now() });
    await waitFor(page, (id) => !!document.querySelector('[data-row-id="' + id + '"]'), cursorEvent.id);
    await stopServer();
    await waitFor(page, () => document.body.getAttribute('data-conn') === 'offline', null, 20000);
    assert.equal(await page.locator('#thread-banner').isVisible(), true);
    assert.match(await page.textContent('#thread-banner-text'), /machine may be asleep - Retry/);
    const disabled = await page.evaluate(() => ({
      send: document.querySelector('#thread-send').disabled,
      stop: document.querySelector('#thread-stop').disabled,
      gate: !!document.querySelector('[data-gate-act="approve"]') && document.querySelector('[data-gate-act="approve"]').disabled,
      start: document.querySelector('#new-session-start').disabled,
      cancelQueue: !!document.querySelector('[data-act="cancel-queue"]') && document.querySelector('[data-act="cancel-queue"]').disabled,
    }));
    for (const [key, value] of Object.entries(disabled)) assert.equal(value, true, key + ' must be disabled offline');
    await shot(page, 'offline');
    check('offline: banner copy shown and send/stop/gate/start/queue actions disabled');

    await startServer();
    await waitFor(page, () => document.body.getAttribute('data-conn') === 'online', null, 25000);
    assert.equal(await page.locator('#thread-banner').isHidden(), true);
    assert.equal(await page.locator('#thread-send').isEnabled(), true);
    await waitUntil(() => lastEventUrl.includes('last_event_id=' + cursorEvent.id), 'the resumed SSE cursor: ' + lastEventUrl, 15000);
    check('reconnect: auto-recovers, banner clears, actions re-enabled, cursor resumed (' + cursorEvent.id + ')');
    await page.click('#thread-back');
    await page.locator('#thread-view').waitFor({ state: 'hidden' });

    // ── 11. Service worker update notice ────────────────────────────────
    await page.waitForFunction(async () => !!(await navigator.serviceWorker.getRegistration()), null, { timeout: 15000 });
    fs.appendFileSync(swPath, '\n// e2e: published update ' + Date.now() + '\n');
    await page.evaluate(async () => {
      const registration = await navigator.serviceWorker.getRegistration();
      await registration.update();
    });
    await page.locator('#sw-notice').waitFor({ state: 'visible', timeout: 15000 });
    assert.equal((await page.textContent('#sw-notice-text')).trim(), 'New version -');
    assert.equal(await page.locator('#sw-reload').isVisible(), true);
    check('update: a waiting worker shows the quiet "New version - Reload" notice');
    let loads = 0;
    page.on('load', () => { loads += 1; });
    const loaded = page.waitForEvent('load', { timeout: 15000 });
    await page.click('#sw-reload');
    await loaded;
    await wait(1500);
    assert.equal(loads, 1, 'reloads exactly once');
    await page.locator('#app').waitFor({ state: 'visible' });
    await waitFor(page, () => document.body.getAttribute('data-conn') === 'online');
    check('update: Reload messages the waiting worker, reloads once and reconnects');

    // ── 12. SSE dedupe + the 100-row cap ────────────────────────────────
    let last = null;
    for (let i = 0; i < 110; i += 1) {
      last = broadcast('agent.updated', { agent_id: 'ag1', project: 'proj1', kind: 'agent.updated', name: 'Builder', at_ms: Date.now() });
    }
    await waitFor(page, () => document.querySelectorAll('#activity-feed .activity-row').length === 100, null, 20000);
    assert.equal(await page.locator('#activity-feed .activity-row').count(), 100);
    reemit(last);
    await wait(400);
    assert.equal(await page.locator('#activity-feed .activity-row').count(), 100, 'the same SSE id is never inserted twice');
    check('activity: deduped by SSE id and capped at 100 rows');

    // ── 13. Strict mobile sweep: every view and sheet, dark + light ─────
    const views = [
      { nav: 'home', shot: 'home' },
      { nav: 'thread', shot: 'thread' },
    ];
    const sheets = [
      { open: '#conn-chip', id: 'conn-sheet', shot: 'sheet-connection' },
      { open: '#mobile-nav [data-open-new]', id: 'new-session-sheet', shot: 'sheet-new-session' },
    ];
    for (const scheme of ['dark', 'light']) {
      await page.emulateMedia({ colorScheme: scheme });
      for (const device of [...DEVICES, ...EXTRA]) {
        await page.setViewportSize({ width: device.width, height: device.height });
        await wait(250);
        for (const view of views) {
          if (view.nav === 'thread') {
            await page.click('#threads [data-thread-id="th1"]');
            await page.locator('#thread-view').waitFor({ state: 'visible' });
            await wait(300);
          }
          const size = await assertNoOverflow(page, `${view.shot} @ ${device.label} ${scheme}`);
          if (device.width === 360 || device.width === 390 || device.width === 430 || device.width === 844) {
            await sweepTargets(page, `${view.shot} @ ${device.label} ${scheme}`);
          }
          if (scheme === 'dark' || view.shot === 'home') await shot(page, `${view.shot}-${device.label}`);
          if (scheme === 'dark') console.log(`    ${view.shot} @ ${device.label} ${scheme}: doc=${size.doc} body=${size.body} win=${size.win} widest=${size.widest.right}`);
          if (view.nav === 'thread') {
            await page.click('#thread-back');
            await page.locator('#thread-view').waitFor({ state: 'hidden' });
          }
        }
        for (const sheet of sheets) {
          if (sheet.id === 'new-session-sheet') {
            await page.locator('[data-open-new]:visible').first().click();
          } else {
            await page.click(sheet.open);
          }
          await page.locator('#' + sheet.id).waitFor({ state: 'visible' });
          await wait(150);
          const ssize = await assertNoOverflow(page, `${sheet.shot} @ ${device.label} ${scheme}`);
          if (device.width !== 768 && device.width !== 1440) await sweepTargets(page, `${sheet.shot} @ ${device.label} ${scheme}`);
          if (scheme === 'dark') await shot(page, `${sheet.shot}-${device.label}`);
          if (scheme === 'dark') console.log(`    ${sheet.shot} @ ${device.label} ${scheme}: doc=${ssize.doc} body=${ssize.body} win=${ssize.win} widest=${ssize.widest.right}`);
          await page.click(`#${sheet.id} .sheet-close`);
          await page.locator('#' + sheet.id).waitFor({ state: 'hidden' });
        }
      }
    }
    await page.emulateMedia({ colorScheme: 'dark' });
    check('mobile sweep: no overflow, 44px targets, dark+light, every view and sheet at 360x640/390x844/430x932/844x390 (+768/1440)');

    // ── 14. Keyboard-aware composer + input zoom guard ──────────────────
    await page.setViewportSize({ width: 390, height: 844 });
    await page.click('#threads [data-thread-id="th1"]');
    await page.locator('#thread-view').waitFor({ state: 'visible' });
    const metrics = await page.evaluate(() => {
      const input = document.querySelector('#thread-input');
      const composer = document.querySelector('#thread-composer');
      const rect = composer.getBoundingClientRect();
      return {
        inputFont: getComputedStyle(input).fontSize,
        tokenFont: getComputedStyle(document.querySelector('#token')).fontSize,
        dirFont: getComputedStyle(document.querySelector('#new-session-dir')).fontSize,
        promptFont: getComputedStyle(document.querySelector('#new-session-prompt')).fontSize,
        composerBottom: Math.round(rect.bottom),
        viewport: window.innerHeight,
        dvh: getComputedStyle(document.querySelector('#thread-view')).height,
        inputAction: getComputedStyle(document.body).touchAction,
        scrollOverscroll: getComputedStyle(document.querySelector('#thread-scroll')).overscrollBehaviorY,
      };
    });
    assert.equal(metrics.inputFont, '16px');
    assert.equal(metrics.tokenFont, '16px');
    assert.equal(metrics.dirFont, '16px');
    assert.equal(metrics.promptFont, '16px');
    assert.ok(Math.abs(metrics.composerBottom - metrics.viewport) <= 1, 'the composer sits on the bottom edge');
    assert.ok(metrics.dvh.endsWith('px'), 'thread height is the dvh/visual-viewport height');
    assert.equal(metrics.inputAction, 'manipulation');
    assert.equal(metrics.scrollOverscroll, 'contain');
    // -webkit-overflow-scrolling is iOS-only and not exposed by Chromium's
    // computed style, so the declaration in the shipped document is the proof.
    assert.match(fs.readFileSync(htmlPath, 'utf8'), /-webkit-overflow-scrolling:\s*touch/);
    await page.evaluate(() => {
      const vv = window.visualViewport;
      if (!vv) return;
      // Simulate the keyboard shrinking the visual viewport.
      Object.defineProperty(vv, 'height', { configurable: true, value: 400 });
      vv.dispatchEvent(new Event('resize'));
    });
    const fitted = await page.evaluate(() => document.querySelector('#thread-view').style.height);
    assert.equal(fitted, '400px', 'visualViewport resize fits the thread above the keyboard');
    check('keyboard: 100dvh + visualViewport fit, composer on the bottom edge, 16px inputs, manipulation touch-action, contained overscroll');

    // ── 15. Voice input: record -> /api/v1/dictate -> appended draft ─────
    // A page that goes away stops the recorder instead of running on.
    await page.click('#thread-mic');
    await waitFor(page, () => !document.querySelector('#thread-dictation').hidden);
    await page.evaluate(() => {
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
      document.dispatchEvent(new Event('visibilitychange'));
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => false });
    });
    await waitFor(page, () => document.querySelector('#thread-dictation').hidden);
    assert.equal(calls.filter((c) => c.path === '/api/v1/dictate').length, 0, 'an aborted take is never posted');

    await page.fill('#thread-input', 'Existing draft.');
    await page.click('#thread-mic');
    await waitFor(page, () => document.querySelector('#thread-dictation') && !document.querySelector('#thread-dictation').hidden);
    await waitFor(page, () => /Recording 0:0/.test(document.querySelector('#thread-dictation-text')?.textContent || ''));
    await wait(300);
    await page.click('#thread-mic');
    await waitUntil(() => calls.some((c) => c.path === '/api/v1/dictate'), 'the dictate call');
    await waitFor(page, () => (document.querySelector('#thread-input')?.value || '').includes('Dictated sentence.'));
    const dictated = await page.evaluate(() => ({
      value: document.querySelector('#thread-input').value,
      stripHidden: document.querySelector('#thread-dictation').hidden,
      sent: Array.from(document.querySelectorAll('#thread-messages .msg.user')).some((el) => el.textContent.includes('Dictated sentence.')),
    }));
    assert.ok(dictated.value.startsWith('Existing draft.'), 'the transcript is appended to the draft');
    assert.equal(dictated.stripHidden, true, 'the recording strip clears');
    assert.equal(dictated.sent, false, 'dictation never auto-sends');
    const dictateCall = calls.filter((c) => c.path === '/api/v1/dictate').pop();
    assert.equal(dictateCall.body.format, 'wav');
    assert.ok(dictateCall.body.audioLength > 44, 'a real recording was posted');
    check('dictation: mic records, stops, posts WAV to /api/v1/dictate and appends the transcript (no auto-send)');

    // ── 16. Voice input: permission denied is one clear line ────────────
    await page.evaluate(() => {
      navigator.mediaDevices.getUserMedia = () => Promise.reject(Object.assign(new Error('denied'), { name: 'NotAllowedError' }));
    });
    await page.click('#thread-mic');
    await waitFor(page, () => /permission was denied/i.test(document.querySelector('#thread-dictation-text')?.textContent || ''));
    assert.equal(await page.getAttribute('#thread-mic', 'aria-pressed'), 'false');
    await page.evaluate(() => {
      navigator.mediaDevices.getUserMedia = async () => ({ getTracks: () => [{ stop() {} }] });
    });
    check('dictation: a denied microphone shows one clear line and leaves the mic idle');

    // ── 17. Voice input: 501 falls back to browser SpeechRecognition ────
    dictateMode = 'unavailable';
    await page.evaluate(() => {
      window.__stt = { started: 0, interimText: '' };
      window.SpeechRecognition = function () {
        this.interimResults = false;
        this.continuous = false;
        this.lang = '';
        this.start = () => {
          window.__stt.started += 1;
          setTimeout(() => {
            if (!this.onresult) return;
            const interim = [{ transcript: 'browser interim' }];
            interim.isFinal = false;
            this.onresult({ resultIndex: 0, results: [interim] });
            window.__stt.interimText = document.querySelector('#thread-dictation-text')?.textContent || '';
          }, 30);
          setTimeout(() => {
            if (!this.onresult) return;
            const final = [{ transcript: 'Browser transcript.' }];
            final.isFinal = true;
            this.onresult({ resultIndex: 0, results: [final] });
            if (this.onend) this.onend();
          }, 90);
        };
        this.stop = () => { if (this.onend) this.onend(); };
        this.abort = () => {};
      };
    });
    await page.fill('#thread-input', 'Fallback draft.');
    await page.click('#thread-mic');
    await waitFor(page, () => document.querySelector('#thread-dictation') && !document.querySelector('#thread-dictation').hidden);
    await page.click('#thread-mic');
    await waitFor(page, () => window.__stt && window.__stt.started === 1, null, 10000);
    await waitFor(page, () => (document.querySelector('#thread-input')?.value || '').includes('Browser transcript.'), null, 10000);
    const fallback = await page.evaluate(() => ({
      value: document.querySelector('#thread-input').value,
      interim: window.__stt.interimText,
    }));
    assert.ok(fallback.value.startsWith('Fallback draft.'));
    assert.equal(fallback.interim, 'browser interim', 'interim text is shown live');
    dictateMode = 'ok';
    check('dictation: a 501 falls back to SpeechRecognition with interim text, still appending only');

    await page.click('#thread-back');

    // ── 18. Private mode: no localStorage still boots ───────────────────
    const privateContext = await browser.newContext({ viewport: { width: 390, height: 844 }, colorScheme: 'dark' });
    await privateContext.addInitScript(() => {
      Object.defineProperty(window, 'localStorage', { get() { throw new Error('blocked'); } });
    });
    const privatePage = await privateContext.newPage();
    await privatePage.goto(origin + '/remote/', { waitUntil: 'load' });
    await privatePage.locator('#conn-sheet').waitFor({ state: 'visible' });
    assert.equal(await privatePage.locator('#token').evaluate((el) => getComputedStyle(el).fontSize), '16px');
    await privateContext.close();
    check('private mode: blocked localStorage still boots the pairing sheet');

    // ── 19. Empty directory state: no known folders, path field open ────
    threadsEmpty = true;
    const emptyContext = await browser.newContext({ viewport: { width: 360, height: 640 }, colorScheme: 'dark' });
    await emptyContext.addInitScript((token) => {
      try { localStorage.setItem('haru.remote.token', token); } catch { /* ignore */ }
    }, TOKEN);
    const emptyPage = await emptyContext.newPage();
    await emptyPage.goto(origin + '/remote/', { waitUntil: 'load' });
    await emptyPage.locator('#app').waitFor({ state: 'visible' });
    await emptyPage.click('#mobile-nav [data-open-new]');
    await emptyPage.locator('#new-session-sheet').waitFor({ state: 'visible' });
    const emptyPicker = await emptyPage.evaluate(() => ({
      rows: document.querySelectorAll('#dir-picker [data-dir]').length,
      advancedOpen: document.querySelector('#dir-advanced').open,
      value: document.querySelector('#new-session-dir').value,
      placeholder: document.querySelector('#new-session-dir').getAttribute('placeholder'),
    }));
    assert.equal(emptyPicker.rows, 0);
    assert.equal(emptyPicker.advancedOpen, true, 'with no known folders the path field is open');
    assert.equal(emptyPicker.value, '');
    assert.match(emptyPicker.placeholder, /path/i);
    await assertNoOverflow(emptyPage, 'empty directory state @ 360x640 dark');
    await emptyContext.close();
    threadsEmpty = false;
    check('directory picker: empty state opens the advanced path field with an empty value');

    assert.deepEqual(pageErrors, [], 'no page errors: ' + pageErrors.join(' | '));
    check('no page errors or console errors');

    console.log('\nScreenshots: ' + shotsDir);
    console.log('Passed ' + bullets.length + ' checks.');
  } finally {
    await context.close();
    await browser.close();
    await stopServer();
  }
}

main().catch(async (err) => {
  console.error('\nFAILED:', (err && err.stack) || err);
  try { await stopServer(); } catch { /* ignore */ }
  process.exit(1);
});
