/* eslint-disable no-undef */
/* HARU Remote service worker: offline shell only, API always live. */
const CACHE = 'haru-remote-v7';
const SCOPE = self.registration.scope;
const ROOT = new URL('../', SCOPE);
const API_ROOT = new URL('api/', ROOT).pathname;
const SHELL = ['', 'manifest.webmanifest', 'icon.svg'].map((path) => new URL(path, SCOPE).href);

self.addEventListener('install', (event) => {
  // Do not skipWaiting here: a new worker waits until the console asks for it,
  // so the page can show "New version - Reload" instead of swapping under it.
  event.waitUntil(caches.open(CACHE).then((cache) => cache.addAll(SHELL)));
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(keys.filter((key) => key !== CACHE).map((key) => caches.delete(key))),
      )
      .then(() => self.clients.claim()),
  );
});

// The console posts this when the user taps Reload on the update notice.
self.addEventListener('message', (event) => {
  if (event.data && event.data.type === 'SKIP_WAITING') self.skipWaiting();
});

self.addEventListener('fetch', (event) => {
  const request = event.request;
  if (request.method !== 'GET') return;
  const url = new URL(request.url);
  if (url.pathname.startsWith(API_ROOT)) return;

  const isShell = SHELL.includes(url.href);
  if (!isShell) return;

  event.respondWith(
    fetch(request)
      .then((response) => {
        const copy = response.clone();
        caches.open(CACHE).then((cache) => cache.put(request, copy)).catch(() => {});
        return response;
      })
      .catch(() => caches.match(request)),
  );
});
