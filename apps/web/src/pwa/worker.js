const { version, shellDigest, entries, assets } = "__MILESTONES_PWA_BUILD__";
const prefix = "milestones-public-shell-";
const cacheName = `${prefix}${version}`;
const origin = self.location.origin;
const home = `${origin}/`;
const publicAssets = new Set(assets.map((asset) => `${origin}${asset}`));
const shell = new Request(home, {
  headers: { Accept: "text/html" },
  credentials: "omit",
  cache: "reload",
  redirect: "error",
});

async function install() {
  const response = await fetch(shell);
  if (!response.ok || !response.headers.get("Content-Type")?.startsWith("text/html")) {
    throw new Error("Could not load the public Milestones shell.");
  }
  const bytes = await response.clone().arrayBuffer();
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  const actual = Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
  if (actual !== shellDigest) throw new Error("The Milestones shell changed during installation.");

  try {
    const cache = await caches.open(cacheName);
    await cache.addAll(
      Array.from(
        publicAssets,
        (asset) =>
          new Request(asset, {
            credentials: "omit",
            cache: "reload",
            redirect: "error",
          })
      )
    );
    // Use this same Accept header when reading the shell. The server varies / by Accept.
    await cache.put(shell, response);
  } catch (error) {
    await caches.delete(cacheName);
    throw error;
  }
  await self.skipWaiting();
}

/** Keeps the files of the release before this one, for pages that are still open. */
async function activate() {
  const names = await caches.keys();
  const old = names.filter(
    (name) =>
      name.startsWith(prefix) &&
      name !== cacheName &&
      /^[a-f0-9]{64}$/.test(name.slice(prefix.length))
  );
  await Promise.all(old.slice(0, -1).map((name) => caches.delete(name)));
  const pages = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
  for (const page of pages) page.postMessage({ type: "release", entries });
}

async function navigate(request) {
  try {
    return await fetch(request);
  } catch (error) {
    const saved = await caches.match(shell, { cacheName });
    if (!saved) throw error;
    return saved;
  }
}

self.addEventListener("install", (event) => event.waitUntil(install()));
self.addEventListener("activate", (event) => event.waitUntil(activate()));
self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET") return;

  // Workspace routes live in the fragment. Non-document requests to / may belong to the API.
  if (
    request.mode === "navigate" &&
    request.destination === "document" &&
    (request.url === home || request.url.startsWith(`${home}#`))
  ) {
    event.respondWith(navigate(request));
  } else if (publicAssets.has(request.url)) {
    event.respondWith(
      caches.match(request, { cacheName }).then((saved) => saved ?? fetch(request))
    );
  } else if (request.url.startsWith(`${origin}/static/`)) {
    // An open page of the release before this one.
    event.respondWith(caches.match(request).then((saved) => saved ?? fetch(request)));
  }
});
