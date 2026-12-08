// Runs the built site (Next's standalone server, .next/standalone/server.js) against the mock API and
// checks routing, headers, the cookie <-> bearer swap and CSRF.
//   cd website && npm run build && npm test
// A recording relay sits between the site and the mock so the test can see exactly what the site
// sends upstream, and it adds an upstream Set-Cookie the site must drop.
import { spawn } from "node:child_process";
import { readdir } from "node:fs/promises";
import { createServer, request as httpRequest } from "node:http";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { startMock } from "../mock/server.mjs";
import { deriveAuthKey } from "../src/dashboard/auth/derive.ts";


const WEBSITE = join(dirname(fileURLToPath(import.meta.url)), "..");
const MOCK_PORT = Number(process.env.MOCK_PORT ?? 8791);
const RELAY_PORT = Number(process.env.RELAY_PORT ?? 8790);
const WORKER_PORT = Number(process.env.WORKER_PORT ?? 8787);
// The server speaks plain HTTP; TLS ends at the gateway, which says so in X-Forwarded-Proto, so the
// browser's Origin is the https one.
const SITE = `http://127.0.0.1:${WORKER_PORT}`;
const ORIGIN = `https://127.0.0.1:${WORKER_PORT}`;
const PASSWORD = "correct horse battery staple";

const mock = await startMock({ port: MOCK_PORT, upstream: true });

let seen = [];
const relay = createServer(async (req, res) => {
  const chunks = [];
  for await (const c of req) {
    chunks.push(c);
  }
  seen.push({ method: req.method, url: req.url, headers: req.headers });
  const headers = { ...req.headers, host: `127.0.0.1:${MOCK_PORT}` };
  const up = await globalThis.fetch(`http://127.0.0.1:${MOCK_PORT}${req.url}`, {
    method: req.method,
    headers,
    body: chunks.length ? Buffer.concat(chunks) : undefined,
  });
  const out = {};
  up.headers.forEach((v, k) => {
    out[k] = v;
  });
  out["set-cookie"] = ["upstream_tracker=1; Path=/"];
  res.writeHead(up.status, out);
  res.end(Buffer.from(await up.arrayBuffer()));
});
await new Promise((r) => relay.listen(RELAY_PORT, "127.0.0.1", r));

const server = spawn(process.execPath, [".next/standalone/server.js"], {
  cwd: WEBSITE,
  stdio: ["ignore", "pipe", "pipe"],
  env: { ...process.env, PORT: String(WORKER_PORT), HOSTNAME: "0.0.0.0", NODE_ENV: "production", API_ORIGIN: `http://127.0.0.1:${RELAY_PORT}` },
});
const trusting = spawn(process.execPath, [".next/standalone/server.js"], {
  cwd: WEBSITE,
  stdio: "ignore",
  env: { ...process.env, PORT: String(WORKER_PORT + 1), HOSTNAME: "0.0.0.0", NODE_ENV: "production", API_ORIGIN: `http://127.0.0.1:${RELAY_PORT}`, CLIENT_IP_HEADER: "cf-connecting-ip" },
});
// Every request arrives as the gateway forwards it.
const fetch = (url, init = {}) => globalThis.fetch(url, { ...init, headers: { "x-forwarded-proto": "https", ...init.headers } });
let log = "";
server.stdout.on("data", (d) => (log += d));
server.stderr.on("data", (d) => (log += d));

let failures = 0;
let passes = 0;
function check(name, ok, detail = "") {
  if (ok) {
    passes++;
    console.log(`  ok    ${name}`);
  } else {
    failures++;
    console.log(`  FAIL  ${name}${detail ? `  (${detail})` : ""}`);
  }
}

async function shutdown(code) {
  server.kill("SIGTERM");
  trusting.kill("SIGTERM");
  relay.close();
  mock.close();
  await sleep(300);
  process.exit(code);
}

try {
  let up = false;
  for (let i = 0; i < 120 && !up; i++) {
    await sleep(500);
    up = await fetch(`${SITE}/healthz`, { redirect: "manual" }).then(() => true, () => false);
  }
  if (!up) {
    console.log(log);
    throw new Error("the web server did not start");
  }

  const web = { origin: ORIGIN, "x-qubit-web": "1", "content-type": "application/json" };
  const get = (path, headers = {}) => fetch(SITE + path, { headers, redirect: "manual" });
  const post = (path, body, headers = web) => fetch(SITE + path, { method: "POST", headers, body: JSON.stringify(body ?? {}), redirect: "manual" });

  console.log("Marketing site");
  {
    const r = await get("/");
    const html = await r.text();
    const csp = r.headers.get("content-security-policy") ?? "";
    check("/ serves the marketing page, Sign in in its header", r.status === 200 && /class="btn btn-sm btn-mac nav-cta" href="\/signin"/.test(html));
    check("/ keeps the marketing CSP (nonce scripts, no wasm, connect-src only to itself)", /script-src 'self' 'nonce-[A-Za-z0-9+/=]+' 'strict-dynamic'/.test(csp) && !csp.includes("wasm") && !csp.includes("unsafe") && csp.includes("connect-src 'self'") && !/connect-src [^;]*(https?:|\*)/.test(csp));
    check("/ Get Business goes to /signin?next=billing", html.includes('href="/signin?next=billing"'));
    check("/ links the docs and the blog's posts", html.includes('href="/docs"') && html.includes('class="post-card" href="/blog/qubit-vs-'));
    // "Compare Qubit" lists comparisons only; the how-tos are on the blog.
    const compareTile = html.slice(html.indexOf('id="compare"'), html.indexOf("</section>", html.indexOf('id="compare"')));
    const compareLinks = [...compareTile.matchAll(/href="\/blog\/([^"]+)"/g)].map((m) => m[1]);
    check("/ Compare Qubit lists only comparisons", compareLinks.length > 0 && compareLinks.every((id) => id.startsWith("qubit-vs-")), compareLinks.join(" "));
    const landing = await (await get("/kubernetes-ide")).text();
    check("a landing page's Compare Qubit cards are comparisons only", landing.includes('class="post-card" href="/blog/qubit-vs-') && !/class="post-card" href="\/blog\/(?!qubit-vs-)/.test(landing));
  }

  // fetch() won't send a Host header of our choosing; node:http will.
  const raw = (path, headers) =>
    new Promise((resolve, reject) => {
      const req = httpRequest(SITE + path, { headers: { "x-forwarded-proto": "https", ...headers } }, (res) => {
        res.resume();
        resolve({ status: res.statusCode, location: res.headers.location });
      });
      req.on("error", reject);
      req.end();
    });

  {
    const r = await get("/healthz");
    check("/healthz -> 200 ok", r.status === 200 && (await r.text()) === "ok", `${r.status}`);
  }

  console.log("Redirects and internal routes");
  for (const host of ["www.usequbit.app", "docs.usequbit.app"]) {
    const r = await raw("//evil.example/x", { host });
    // Next itself may first collapse the slashes (308 to a path); either way it stays on our hosts.
    const safe = !!r.location && (r.location.startsWith("https://usequbit.app/") || /^\/(?!\/)/.test(r.location));
    check(`${host}//evil.example/x stays on usequbit.app`, (r.status === 301 || r.status === 308) && safe, `${r.status} ${r.location}`);
  }
  for (const [host, path, to] of [
    ["www.usequbit.app", "/download?x=1", "https://usequbit.app/download?x=1"],
    ["docs.usequbit.app", "/", "https://usequbit.app/docs"],
    ["docs.usequbit.app", "/teams/roles", "https://usequbit.app/docs/teams/roles"],
  ]) {
    const r = await raw(path, { host });
    check(`${host}${path} -> 301 ${to}`, r.status === 301 && r.location === to, `${r.status} ${r.location}`);
  }
  {
    // Next can't tell plain HTTP from a gateway that sends no X-Forwarded-Proto, so the site never
    // redirects on it (the gateway does); a redirect here would loop.
    const r = await raw("/", { host: "usequbit.app", "x-forwarded-proto": "" });
    check("usequbit.app without X-Forwarded-Proto is served, not redirected", r.status === 200, `${r.status} ${r.location}`);
  }
  for (const path of ["/dashboard-app", "/md", "/md/blog/qubit-vs-k9s"]) {
    for (const headers of [{}, { "next-router-prefetch": "1" }, { purpose: "prefetch" }]) {
      const r = await get(path, headers);
      await r.arrayBuffer();
      check(`${path} is internal -> 404 ${JSON.stringify(headers)}`, r.status === 404, `${r.status}`);
    }
  }
  {
    const r = await get("/", { purpose: "prefetch" });
    await r.arrayBuffer();
    check("a prefetch still gets the CSP", (r.headers.get("content-security-policy") ?? "").includes("nonce-"));
  }

  console.log("Icons");
  for (const path of ["/", "/blog", "/blog/qubit-vs-k9s", "/blog/qubit-vs-teleport", "/download", "/kubernetes-gui-mac", "/ssh-client-mac", "/nope"]) {
    const html = await (await get(path)).text();
    const defined = new Set([...html.matchAll(/<symbol id="([\w-]+)"/g)].map((m) => m[1]));
    const missing = [...new Set([...html.matchAll(/<use href="#([\w-]+)"/g)].map((m) => m[1]))].filter((id) => !defined.has(id));
    check(`${path} defines every icon it uses`, missing.length === 0, missing.join(" "));
    if (path !== "/") check(`${path} carries only the icons it needs`, !defined.has("i-helm"), [...defined].length);
  }

  console.log("Markdown for agents");
  for (const path of ["/", "/blog", "/blog/qubit-vs-k9s", "/download", "/kubernetes-gui-mac", "/docs", "/docs/teams/roles"]) {
    const r = await get(path, { accept: "text/markdown" });
    const text = await r.text();
    check(`${path} as Markdown`, r.status === 200 && r.headers.get("content-type")?.startsWith("text/markdown") && text.startsWith("#"), `${r.status}`);
  }

  console.log("Blog");
  {
    const r = await get("/blog/");
    await r.arrayBuffer();
    check("/blog/ -> 308 /blog", r.status === 308 && r.headers.get("location") === "/blog", `${r.status} ${r.headers.get("location")}`);
  }
  for (const path of ["/blog", "/blog/qubit-vs-termius", "/blog/qubit-vs-k9s"]) {
    const r = await get(path);
    const html = await r.text();
    const csp = r.headers.get("content-security-policy") ?? "";
    check(
      `${path} serves a page with the marketing CSP and no style attributes`,
      r.status === 200 && html.includes('<main>') && !csp.includes("wasm") && !/\sstyle="/.test(html) && !html.includes('href="/#mark"'),
      `${r.status}`,
    );
  }
  for (const path of ["/blog/nope", "/blog/qubit-vs-termius/x"]) {
    const r = await get(path);
    await r.arrayBuffer();
    check(`${path} -> 404`, r.status === 404, `${r.status}`);
  }
  {
    const sitemap = await (await get("/sitemap.xml")).text();
    check("the sitemap lists every post", sitemap.includes("https://usequbit.app/blog/qubit-vs-teleport") && sitemap.includes("<loc>https://usequbit.app/blog</loc>"));
    // Every comparison and landing page is in the sitemap and both llms files.
    const pages = [
      ...(await readdir(join(WEBSITE, "src/content/blog"))).filter((f) => f.endsWith(".mdx")).map((f) => `/blog/${f.slice(0, -4)}`),
      ...(await readdir(join(WEBSITE, "src/content/landing"))).filter((f) => f.endsWith(".mdx")).map((f) => `/${f.slice(0, -4)}`),
    ];
    const llms = await (await get("/llms.txt")).text();
    const llmsFull = await (await get("/llms-full.txt")).text();
    for (const page of pages) {
      const url = `https://usequbit.app${page}`;
      check(`${page} is in the sitemap and both llms files`, sitemap.includes(`<loc>${url}</loc>`) && llms.includes(`](${url})`) && llmsFull.includes(`URL: ${url}\n`));
    }
    const post = await (await get("/blog/qubit-vs-freelens")).text();
    check("a post with questions has FAQPage JSON-LD and a Questions heading", post.includes('"@type":"FAQPage"') && post.includes('id="questions"'));
    // Cloudflare's email obfuscation would turn `deploy@bastion.example.com` into "[email protected]".
    const tunnel = await (await get("/blog/ssh-tunnel")).text();
    const article = tunnel.slice(tunnel.indexOf("<article"), tunnel.lastIndexOf("</article>"));
    check(
      "how-to commands keep user@host out of Cloudflare's email matcher",
      article.includes("bastion.example.com") && !/[\w.%+-]@[\w-]+\.[A-Za-z]/.test(article),
    );
    const feed = await get("/blog/feed.xml");
    check("the blog has an RSS feed", feed.status === 200 && (await feed.text()).includes("<rss"));
  }

  console.log("Dashboard routes");
  const appHtml = await (await get("/signin")).text();
  const assetJs = appHtml.match(/\/_next\/static\/[^"]+\.js/)?.[0];
  for (const path of ["/signin", "/signin?next=billing", "/signin/magic", "/setup", "/admin", "/account", "/orgs", "/orgs/0b8e2a4c-1d2e-4f50-9a6b-7c8d9e0f1a2b", "/orgs/abc/members", "/orgs/abc/billing", "/orgs/abc/audit/"]) {
    const r = await fetch(SITE + path);
    const html = await r.text();
    const csp = r.headers.get("content-security-policy") ?? "";
    check(
      `${path} -> the dashboard with the app CSP`,
      r.status === 200 && html.includes('data-app="dashboard"') && csp.includes("'wasm-unsafe-eval'") && csp.includes("connect-src 'self'") && csp.includes("worker-src 'self'"),
      `${r.status}`,
    );
  }
  for (const path of ["/orgs/abc/settings", "/orgs/a/b/c", "/app-nope", "/account/x", "/setup/x", "/signin/magic/x", "/admin/email"]) {
    const r = await get(path);
    await r.arrayBuffer();
    check(`${path} -> 404`, r.status === 404, `${r.status}`);
  }
  {
    const r = await get(assetJs);
    await r.arrayBuffer();
    check(`${assetJs} is immutable`, r.status === 200 && !!r.headers.get("cache-control")?.includes("immutable"));
    const h = await get("/signin");
    await h.arrayBuffer();
    check("app HTML is never cached (it carries a per-request nonce)", !!h.headers.get("cache-control")?.includes("no-store"), h.headers.get("cache-control"));
    check("app HTML has HSTS and DENY framing", !!h.headers.get("strict-transport-security") && h.headers.get("x-frame-options") === "DENY");
    // The vault's account creation (crates/qubit-wasm) ships as a hashed asset next to its worker.
    const wasm = (await readdir(join(WEBSITE, ".next/static/media"))).find((n) => n.endsWith(".wasm"));
    const w = wasm ? await get(`/_next/static/media/${wasm}`) : null;
    const bytes = w ? new Uint8Array(await w.arrayBuffer()) : new Uint8Array();
    check(
      `/_next/static/media/${wasm} is application/wasm, immutable`,
      !!w && w.status === 200 && w.headers.get("content-type") === "application/wasm" && !!w.headers.get("cache-control")?.includes("immutable") && bytes[0] === 0 && bytes[1] === 0x61,
      `${wasm} ${w?.status} ${w?.headers.get("content-type")}`,
    );
  }

  console.log("CSRF");
  {
    const email = { email: "ada@acme.dev" };
    let r = await post("/api/v1/auth/prelogin", email, { origin: ORIGIN, "content-type": "application/json" });
    check("POST without X-Qubit-Web -> 403", r.status === 403, `${r.status}`);
    r = await post("/api/v1/auth/prelogin", email, { ...web, origin: "https://evil.example" });
    check("POST with a foreign Origin -> 403", r.status === 403, `${r.status}`);
    r = await post("/api/v1/auth/prelogin", email, { "x-qubit-web": "1", "content-type": "application/json" });
    check("POST without Origin -> 403", r.status === 403, `${r.status}`);
    r = await post("/api/v1/auth/prelogin", email, { ...web, "sec-fetch-site": "cross-site" });
    check("POST with Sec-Fetch-Site cross-site -> 403", r.status === 403, `${r.status}`);
    r = await get("/api/v1/server", { origin: "https://evil.example" });
    check("GET with a foreign Origin -> 403", r.status === 403, `${r.status}`);
    r = await get("/api/v1/server");
    const info = await r.json();
    check("GET /api/v1/server without Origin -> 200", r.status === 200 && typeof info.billing === "boolean", `${r.status}`);
    check("API answers are no-store with a deny-all CSP", r.headers.get("cache-control") === "no-store" && (r.headers.get("content-security-policy") ?? "").startsWith("default-src 'none'"));
  }

  console.log("Blocked paths");
  for (const [method, path] of [
    ["POST", "/api/v1/auth/register"],
    ["POST", "/api/v1/auth/register/"],
    ["POST", "/api/v1/auth/recover/start"],
    ["POST", "/api/v1/auth/recover/finish"],
    ["POST", "/api/v1/sync/push"],
    ["GET", "/api/v1/sync/pull"],
    // First-run setup is for self-hosted servers serving the dashboard themselves.
    ["POST", "/api/v1/setup/check"],
    ["POST", "/api/v1/setup/account"],
    ["POST", "/api/v1/setup"],
  ]) {
    seen = [];
    const r = method === "GET" ? await get(path) : await post(path, {});
    await r.arrayBuffer();
    // Next redirects a trailing slash (308) before the proxy sees it; either way nothing goes upstream.
    check(`${method} ${path} -> 403, never upstream`, (r.status === 403 || (path.endsWith("/") && r.status === 308)) && seen.length === 0, `${r.status}, ${seen.length} upstream`);
  }
  for (const path of ["/api/v1/../../webhooks/stripe", "/api/v1/%2e%2e/webhooks/stripe", "/api/v1//webhooks/stripe"]) {
    seen = [];
    const r = await fetch(SITE + path, { method: "POST", headers: web, body: "{}" });
    await r.arrayBuffer();
    // The proxy keeps the /api/ prefix, so nothing it forwards can land on the server's /webhooks/*.
    check(`POST ${path} never reaches /webhooks`, seen.every((s) => s.url.startsWith("/api/")), `${r.status} ${seen.map((s) => s.url)}`);
  }
  {
    seen = [];
    const r = await fetch(`${SITE}/webhooks/stripe`, { method: "POST", body: "{}" });
    await r.arrayBuffer();
    check("POST /webhooks/stripe is not proxied", seen.length === 0 && r.status !== 200, `${r.status}`);
  }

  {
    seen = [];
    const big = "x".repeat(3 * 1024 * 1024);
    let r = await fetch(`${SITE}/api/v1/auth/prelogin`, { method: "POST", headers: web, body: big });
    await r.arrayBuffer();
    check("a body over 1 MB -> 413, never upstream", r.status === 413 && seen.length === 0, `${r.status}`);
    // Without a Content-Length (chunked), the size is counted while reading.
    const stream = new ReadableStream({ start(c) { for (let i = 0; i < 3; i++) c.enqueue(new TextEncoder().encode(big.slice(0, 1024 * 1024))); c.close(); } });
    r = await fetch(`${SITE}/api/v1/auth/prelogin`, { method: "POST", headers: web, body: stream, duplex: "half" });
    await r.arrayBuffer();
    check("a chunked body over 1 MB -> 413, never upstream", r.status === 413 && seen.length === 0, `${r.status}`);
  }

  console.log("Session cookie");
  let cookie;
  {
    const pre = await (await post("/api/v1/auth/prelogin", { email: "ada@acme.dev" })).json();
    const authKey = await deriveAuthKey(PASSWORD, pre.kdf_salt, pre.kdf);

    const bad = await post("/api/v1/auth/login", { email: "ada@acme.dev", auth_key: "AAAA", device: "Web" });
    const badBody = await bad.json();
    check("wrong key -> 401 invalid_credentials", bad.status === 401 && badBody.error === "invalid_credentials", `${bad.status} ${badBody.error}`);

    seen = [];
    const r = await post("/api/v1/auth/login", { email: "ada@acme.dev", auth_key: authKey, device: "Web" }, { ...web, cookie: "qubit_session=stale", authorization: "Bearer forged" });
    const body = await r.json();
    const setCookies = r.headers.getSetCookie();
    cookie = setCookies.find((c) => c.startsWith("qubit_session="));
    check("login -> 200", r.status === 200, `${r.status}`);
    check("login strips token from the JSON", !("token" in body) && !!body.expires_at, JSON.stringify(Object.keys(body)));
    check(
      "login sets qubit_session HttpOnly; Secure; SameSite=Lax; Path=/; Expires",
      !!cookie && /HttpOnly/.test(cookie) && /Secure/.test(cookie) && /SameSite=Lax/.test(cookie) && /Path=\//.test(cookie) && /Expires=\w{3}, \d\d \w{3} \d{4}/.test(cookie) && /^qubit_session=qbs_/.test(cookie),
      cookie,
    );
    check("upstream Set-Cookie is dropped", !setCookies.some((c) => c.startsWith("upstream_tracker")), setCookies.join(" | "));
    const marker = setCookies.find((c) => c.startsWith("qubit_signed_in="));
    check(
      "login sets the readable qubit_signed_in=1 marker, expiring with the session",
      !!marker && /^qubit_signed_in=1;/.test(marker) && !/HttpOnly/.test(marker) && /Secure/.test(marker) && marker.match(/Expires=[^;]+/)?.[0] === cookie.match(/Expires=[^;]+/)?.[0],
      marker,
    );
    const sent = seen.at(-1)?.headers ?? {};
    check("login sends no Authorization or Cookie upstream", !sent.authorization && !sent.cookie, JSON.stringify(sent));
  }
  const jar = cookie.split(";")[0];
  const token = jar.split("=")[1];
  {
    seen = [];
    const r = await get("/api/v1/account", { cookie: `${jar}; other=1`, authorization: "Bearer forged" });
    const acct = await r.json();
    const sent = seen.at(-1)?.headers ?? {};
    {
      seen = [];
      const ip = await get("/api/v1/server", { "cf-connecting-ip": "6.6.6.6", "x-forwarded-for": "6.6.6.6, 203.0.113.7" });
      await ip.arrayBuffer();
      const xff = seen.at(-1)?.headers["x-forwarded-for"];
      check("upstream gets the gateway's client IP, never the visitor's cf-connecting-ip", xff === "203.0.113.7", xff);
    }
    {
      // A second server trusting cf-connecting-ip, as behind Cloudflare.
      seen = [];
      const ip = await fetch(`http://127.0.0.1:${WORKER_PORT + 1}/api/v1/server`, { headers: { "cf-connecting-ip": "198.51.100.4", "x-forwarded-for": "198.51.100.4, 172.68.1.1" } });
      await ip.arrayBuffer();
      const xff = seen.at(-1)?.headers["x-forwarded-for"];
      check("with CLIENT_IP_HEADER=cf-connecting-ip, upstream gets that header's IP", xff === "198.51.100.4", xff);
    }
    check("cookie -> Bearer: GET /api/v1/account 200", r.status === 200 && acct.email === "ada@acme.dev", `${r.status}`);
    check("upstream gets Bearer from the cookie, not the browser's Authorization", sent.authorization === `Bearer ${token}`, sent.authorization);
    check("upstream gets no Cookie header", !sent.cookie);
    // A session from before the marker existed gets one; nothing from upstream gets through.
    check("upstream Set-Cookie dropped on API calls", !r.headers.getSetCookie().some((c) => c.startsWith("upstream_tracker")), r.headers.getSetCookie().join(" | "));
    check("a session without the marker gets qubit_signed_in=1", r.headers.getSetCookie().some((c) => /^qubit_signed_in=1;.*Max-Age=\d+/.test(c)), r.headers.getSetCookie().join(" | "));
    const again = await get("/api/v1/account", { cookie: `${jar}; qubit_signed_in=1` });
    await again.arrayBuffer();
    check("with the marker, an API call sets no cookie", !again.headers.getSetCookie().length, again.headers.getSetCookie().join(" | "));

    const orgs = await (await get("/api/v1/orgs", { cookie: jar })).json();
    const acme = orgs.find((o) => o.name === "Acme");
    const billing = await get(`/api/v1/orgs/${acme.id}/billing`, { cookie: jar });
    check("GET billing through the proxy -> 200", billing.status === 200, `${billing.status}`);

    const anon = await get("/api/v1/account");
    await anon.arrayBuffer();
    check("no cookie -> 401 and the cookie is cleared", anon.status === 401 && anon.headers.getSetCookie().some((c) => c.startsWith("qubit_session=;") && /Max-Age=0/.test(c)));
    check("a 401 clears the qubit_signed_in marker", anon.headers.getSetCookie().some((c) => c.startsWith("qubit_signed_in=;") && /Max-Age=0/.test(c)));

    const role = await fetch(`${SITE}/api/v1/orgs/${acme.id}/members/x/role`, { method: "PUT", headers: { cookie: jar, "content-type": "application/json" }, body: '{"role":"admin"}' });
    await role.arrayBuffer();
    check("PUT with the cookie but no X-Qubit-Web -> 403", role.status === 403, `${role.status}`);
  }

  console.log("Email sign-in links");
  {
    seen = [];
    const bad = await post("/api/v1/auth/magic/finish", { token: "qbm_nope" }, { ...web, cookie: "qubit_session=stale" });
    const badBody = await bad.json();
    check("unknown link -> 401 magic_link_invalid, no session cookie", bad.status === 401 && badBody.error === "magic_link_invalid" && !bad.headers.getSetCookie().some((c) => /^qubit_session=qbs_/.test(c)), `${bad.status} ${badBody.error}`);
    check("magic finish sends no Authorization upstream", !seen.at(-1)?.headers.authorization, seen.at(-1)?.headers.authorization);

    const totp = await post("/api/v1/auth/magic/finish", { token: "qbm_demo_grace" });
    const totpBody = await totp.json();
    check("two-factor account -> 401 totp_required, no cookie", totp.status === 401 && totpBody.error === "totp_required" && !totp.headers.getSetCookie().some((c) => /^qubit_session=qbs_/.test(c)));

    const r = await post("/api/v1/auth/magic/finish", { token: "qbm_demo_ada" }, { ...web, authorization: "Bearer forged" });
    const body = await r.json();
    const set = r.headers.getSetCookie().find((c) => c.startsWith("qubit_session="));
    check("magic finish -> 200 sets qubit_session HttpOnly; Secure; SameSite=Lax", r.status === 200 && !!set && /HttpOnly/.test(set) && /Secure/.test(set) && /SameSite=Lax/.test(set) && /^qubit_session=qbs_/.test(set), set);
    check("magic finish strips token from the JSON", !("token" in body) && body.account?.email === "ada@acme.dev", JSON.stringify(Object.keys(body)));
    const magicJar = set.split(";")[0];

    const acct = await (await get("/api/v1/account", { cookie: magicJar })).json();
    check("the link's cookie is a session (GET /account, is_admin)", acct.email === "ada@acme.dev" && acct.is_admin === true);
    const overview = await get("/api/v1/admin/overview", { cookie: magicJar });
    const ov = await overview.json();
    check("GET /admin/overview through the proxy -> 200, web session flagged", overview.status === 200 && ov.email?.password_required === true, `${overview.status}`);
    const put = await fetch(`${SITE}/api/v1/admin/email`, { method: "PUT", headers: { ...web, cookie: magicJar }, body: JSON.stringify({ provider: "smtp", host: "smtp.example.com", port: 587, security: "starttls", from: "noreply@example.com" }) });
    const putBody = await put.json();
    check("PUT /admin/email with a web session -> 403 password_required", put.status === 403 && putBody.error === "password_required", `${put.status} ${putBody.error}`);
  }
  {
    const r = await post("/api/v1/auth/logout", {}, { ...web, cookie: jar });
    await r.arrayBuffer();
    const cleared = r.headers.getSetCookie().find((c) => c.startsWith("qubit_session="));
    check("logout clears the cookie", r.status < 300 && !!cleared && /Max-Age=0/.test(cleared), `${r.status} ${cleared}`);
    const after = await get("/api/v1/account", { cookie: jar });
    await after.arrayBuffer();
    check("the old cookie no longer works", after.status === 401, `${after.status}`);
  }
} catch (e) {
  failures++;
  console.log(`  FAIL  ${e.stack}`);
}

console.log(`\n${passes} passed, ${failures} failed`);
await shutdown(failures ? 1 : 0);
