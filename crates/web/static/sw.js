// Runs even while Hubbub is closed: it shows notifications, and opens the app without a network.
"use strict";

const SAVED = "hubbub";
const FIND = { ignoreVary: true };

// The name of an asset changes with its content, so a saved one is always right.
const isAsset = (path) => /^\/assets\/[\w-]+-[0-9a-f]{12}\.\w+$/.test(path);
const isPage = (path) => !/^\/(api|ws|frame|healthz|readyz)(\/|$)/.test(path) && !/\.\w+$/.test(path);

self.addEventListener("install", (event) => {
  self.skipWaiting();
  event.waitUntil(fetch("/").then(save).catch(() => {}));
});
self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));

self.addEventListener("fetch", (event) => {
  const { request } = event;
  const url = new URL(request.url);
  if (request.method !== "GET" || url.origin !== self.location.origin) return;
  if (isAsset(url.pathname)) event.respondWith(asset(request));
  else if (request.mode === "navigate" && isPage(url.pathname)) event.respondWith(page(event));
});

async function asset(request) {
  return (await caches.match(request, FIND)) || fetch(request);
}

async function page(event) {
  const saved = await caches.match("/", FIND);
  const fresh = fetch(event.request).then((response) => {
    if (response.status >= 500) throw new Error("the server is not well");
    event.waitUntil(save(response.clone()).catch(() => {}));
    return response;
  });
  if (!saved) return fresh;
  // On a bad connection, do not wait for ages.
  const late = new Promise((done) => setTimeout(done, 4000, saved));
  return Promise.race([fresh, late]).catch(() => saved);
}

// Keeps the page with everything it needs to start, and throws away what belonged to older ones.
async function save(response) {
  if (!response.ok || !(response.headers.get("content-type") || "").startsWith("text/html")) return;
  const cache = await caches.open(SAVED);
  const names = new Set((await response.clone().text()).match(/\/assets\/[\w.-]+/g) || []);
  if (!names.size) return;
  await Promise.all([...names].map(async (name) => (await cache.match(name, FIND)) || cache.add(name)));
  await cache.put("/", response);
  for (const { url } of await cache.keys()) {
    const path = new URL(url).pathname;
    if (path !== "/" && !names.has(path)) await cache.delete(url, FIND);
  }
}

// ---- Notifications ----

const windows = () => self.clients.matchAll({ type: "window", includeUncontrolled: true });

self.addEventListener("push", (event) => event.waitUntil(show(event.data?.json())));

async function show(note) {
  if (!note) return;
  // An app that is on the screen speaks for itself. iPhones insist on a notification all the same.
  const visible = (await windows()).some((w) => w.visibilityState === "visible");
  const subscription = await self.registration.pushManager.getSubscription();
  if (visible && !subscription?.endpoint.includes("push.apple.com")) return;
  await self.registration.showNotification(note.title, {
    body: note.body,
    tag: note.tag,
    renotify: true,
    timestamp: note.at,
    icon: "/icon-192.png",
    badge: "/badge.png",
    data: { url: note.url },
    ...(note.rings && { requireInteraction: true, vibrate: [400, 200, 400, 200, 400, 900, 400, 200, 400] }),
  });
  if (!note.rings) return self.navigator.setAppBadge?.();
  // Nobody can answer any more once it has stopped ringing.
  const left = note.at + note.rings * 1000 - Date.now();
  await new Promise((done) => setTimeout(done, Math.max(left, 1000)));
  for (const old of await self.registration.getNotifications({ tag: note.tag })) old.close();
}

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(open(event.notification.data?.url || "/"));
});

async function open(url) {
  const all = await windows();
  const best = all.find((w) => w.visibilityState === "visible") || all[0];
  if (!best) return self.clients.openWindow(url);
  best.postMessage({ open: url });
  return best.focus();
}

// The browser swaps the subscription now and then.
self.addEventListener("pushsubscriptionchange", (event) => event.waitUntil(renew()));

async function renew() {
  const { key } = await (await fetch("/api/push/key")).json();
  const options = { userVisibleOnly: true, applicationServerKey: key };
  const subscription = await self.registration.pushManager.subscribe(options);
  const headers = { "content-type": "application/json" };
  await fetch("/api/push", { method: "PUT", headers, body: JSON.stringify(subscription) });
}
