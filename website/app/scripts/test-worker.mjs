// Runs the real Worker (src/worker.js) under `wrangler dev` in local mode against the built dist/
// and the mock API, and checks routing, headers, the cookie <-> bearer swap and CSRF. Never deploys.
//   cd website && npm run build && cd app && node scripts/test-worker.mjs
// A recording relay sits between the Worker and the mock so the test can see exactly what the
// Worker sends upstream, and it adds an upstream Set-Cookie the Worker must drop.
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { startMock } from "../mock/server.mjs";
import { deriveAuthKey } from "../src/auth/derive.ts";

// wrangler's local https uses a self-signed certificate.
process.env.NODE_TLS_REJECT_UNAUTHORIZED = "0";

const WEBSITE = join(dirname(fileURLToPath(import.meta.url)), "../..");
const MOCK_PORT = 8791;
const RELAY_PORT = 8790;
const WORKER_PORT = Number(process.env.WORKER_PORT ?? 8787);
const SITE = `https://localhost:${WORKER_PORT}`;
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
  const up = await fetch(`http://127.0.0.1:${MOCK_PORT}${req.url}`, {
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

const wrangler = spawn(
  "npx",
  ["wrangler", "dev", "--local", "--port", String(WORKER_PORT), "--local-protocol", "https", "--var", `API_ORIGIN:http://127.0.0.1:${RELAY_PORT}`, "--show-interactive-dev-session=false"],
  { cwd: WEBSITE, stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, WRANGLER_SEND_METRICS: "false" } },
);
let log = "";
wrangler.stdout.on("data", (d) => (log += d));
wrangler.stderr.on("data", (d) => (log += d));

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
  wrangler.kill("SIGINT");
  relay.close();
  mock.close();
  await sleep(300);
  process.exit(code);
}

try {
  let up = false;
  for (let i = 0; i < 120 && !up; i++) {
    await sleep(500);
    up = await fetch(`${SITE}/robots.txt`, { redirect: "manual" }).then(() => true, () => false);
  }
  if (!up) {
    console.log(log);
    throw new Error("wrangler dev did not start");
  }

  const web = { origin: SITE, "x-qubit-web": "1", "content-type": "application/json" };
  const get = (path, headers = {}) => fetch(SITE + path, { headers, redirect: "manual" });
  const post = (path, body, headers = web) => fetch(SITE + path, { method: "POST", headers, body: JSON.stringify(body ?? {}), redirect: "manual" });

  console.log("Marketing site");
  {
    const r = await get("/");
    const html = await r.text();
    const csp = r.headers.get("content-security-policy") ?? "";
    check("/ serves the marketing page", r.status === 200 && html.includes('class="signin" href="/signin"'));
    check("/ keeps the marketing CSP (no wasm, no connect-src)", csp.includes("script-src 'self'") && !csp.includes("wasm") && !csp.includes("connect-src"));
    check("/ Get Business goes to /signin?next=billing", html.includes('href="/signin?next=billing"'));
  }

  console.log("Dashboard routes");
  const appHtml = await (await get("/signin")).text();
  const assetJs = appHtml.match(/\/app-assets\/[^"]+\.js/)?.[0];
  for (const path of ["/signin", "/signin?next=billing", "/account", "/orgs", "/orgs/0b8e2a4c-1d2e-4f50-9a6b-7c8d9e0f1a2b", "/orgs/abc/members", "/orgs/abc/billing", "/orgs/abc/audit/"]) {
    const r = await get(path);
    const html = await r.text();
    const csp = r.headers.get("content-security-policy") ?? "";
    check(
      `${path} -> app.html with the app CSP`,
      r.status === 200 && html.includes('<div id="root">') && csp.includes("'wasm-unsafe-eval'") && csp.includes("connect-src 'self'") && csp.includes("worker-src 'self'"),
      `${r.status}`,
    );
  }
  for (const path of ["/orgs/abc/settings", "/orgs/a/b/c", "/app-nope", "/account/x"]) {
    const r = await get(path);
    await r.arrayBuffer();
    check(`${path} -> 404`, r.status === 404, `${r.status}`);
  }
  {
    const r = await get(assetJs);
    await r.arrayBuffer();
    check(`${assetJs} is immutable with the app CSP`, r.status === 200 && r.headers.get("cache-control")?.includes("immutable") && (r.headers.get("content-security-policy") ?? "").includes("wasm"));
    const h = await get("/signin");
    await h.arrayBuffer();
    check("app HTML revalidates", h.headers.get("cache-control") === "public, max-age=0, must-revalidate", h.headers.get("cache-control"));
    check("app HTML has HSTS and DENY framing", !!h.headers.get("strict-transport-security") && h.headers.get("x-frame-options") === "DENY");
  }

  console.log("CSRF");
  {
    const email = { email: "ada@acme.dev" };
    let r = await post("/api/v1/auth/prelogin", email, { origin: SITE, "content-type": "application/json" });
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
    check("API answers are no-store with the app CSP", r.headers.get("cache-control") === "no-store" && (r.headers.get("content-security-policy") ?? "").includes("connect-src"));
  }

  console.log("Blocked paths");
  for (const [method, path] of [
    ["POST", "/api/v1/auth/register"],
    ["POST", "/api/v1/auth/register/"],
    ["POST", "/api/v1/auth/recover/start"],
    ["POST", "/api/v1/auth/recover/finish"],
    ["POST", "/api/v1/sync/push"],
    ["GET", "/api/v1/sync/pull"],
  ]) {
    seen = [];
    const r = method === "GET" ? await get(path) : await post(path, {});
    await r.arrayBuffer();
    check(`${method} ${path} -> 403, never upstream`, r.status === 403 && seen.length === 0, `${r.status}, ${seen.length} upstream`);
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
    check("cookie -> Bearer: GET /api/v1/account 200", r.status === 200 && acct.email === "ada@acme.dev", `${r.status}`);
    check("upstream gets Bearer from the cookie, not the browser's Authorization", sent.authorization === `Bearer ${token}`, sent.authorization);
    check("upstream gets no Cookie header", !sent.cookie);
    check("upstream Set-Cookie dropped on API calls", !r.headers.getSetCookie().length, r.headers.getSetCookie().join(" | "));

    const orgs = await (await get("/api/v1/orgs", { cookie: jar })).json();
    const acme = orgs.find((o) => o.name === "Acme");
    const billing = await get(`/api/v1/orgs/${acme.id}/billing`, { cookie: jar });
    check("GET billing through the proxy -> 200", billing.status === 200, `${billing.status}`);

    const anon = await get("/api/v1/account");
    await anon.arrayBuffer();
    check("no cookie -> 401 and the cookie is cleared", anon.status === 401 && anon.headers.getSetCookie().some((c) => c.startsWith("qubit_session=;") && /Max-Age=0/.test(c)));

    const role = await fetch(`${SITE}/api/v1/orgs/${acme.id}/members/x/role`, { method: "PUT", headers: { cookie: jar, "content-type": "application/json" }, body: '{"role":"admin"}' });
    await role.arrayBuffer();
    check("PUT with the cookie but no X-Qubit-Web -> 403", role.status === 403, `${role.status}`);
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
