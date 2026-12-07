// Mock backend for the dashboard.
//   node mock/server.mjs             dev: the Worker's own /api proxy (server/api-proxy.js: cookie <->
//                                    bearer, CSRF, blocked paths) in front of the mock API
//   node mock/server.mjs --upstream  the bare mock API with Bearer auth, as API_ORIGIN for the site (npm start)
//   MOCK_FRESH=1                     a brand-new self-hosted server: no accounts, setup_needed, the
//                                    setup link printed (token MOCK_SETUP_TOKEN or a fixed default)
//   MOCK_SELF_HOSTED=1               the server's own cookie handling instead of the Worker proxy
//                                    (implied by MOCK_FRESH): what a self-hosted server does when it
//                                    serves the dashboard itself, so /setup/* isn't blocked
// Env: MOCK_PORT (8788), MOCK_BILLING=off (a self-hosted server without Stripe), MOCK_SITE_ORIGIN,
// MOCK_EMAIL=settings|env|none (the email provider the server starts with).
import { createServer } from "node:http";
import { proxyApi } from "../server/api-proxy.js";
import { createMockApi } from "./api.mjs";
import { selfHostedApi } from "./self-hosted.mjs";

export async function startMock({ port = Number(process.env.MOCK_PORT ?? 8788), upstream = process.argv.includes("--upstream") } = {}) {
  const fresh = process.env.MOCK_FRESH === "1";
  const selfHosted = fresh || process.env.MOCK_SELF_HOSTED === "1";
  const api = await createMockApi({
    billing: process.env.MOCK_BILLING !== "off" && !selfHosted,
    siteOrigin: process.env.MOCK_SITE_ORIGIN ?? `http://localhost:${process.env.PORT ?? 5173}`,
    fresh,
    setupToken: process.env.MOCK_SETUP_TOKEN,
    emailMode: process.env.MOCK_EMAIL ?? "settings",
  });
  const upstreamFetch = (url, init) => api(new Request(url, init));

  const server = createServer(async (req, res) => {
    try {
      const host = req.headers.host ?? `127.0.0.1:${port}`;
      const chunks = [];
      for await (const c of req) {
        chunks.push(c);
      }
      const body = chunks.length ? Buffer.concat(chunks) : undefined;
      const headers = new Headers();
      for (const [k, v] of Object.entries(req.headers)) {
        if (typeof v === "string") {
          headers.set(k, v);
        }
      }
      const request = new Request(`http://${host}${req.url}`, { method: req.method, headers, body: req.method === "GET" || req.method === "HEAD" ? undefined : body });
      const response = upstream ? await api(request) : selfHosted ? await selfHostedApi(request, api) : await proxyApi(request, { API_ORIGIN: "http://mock.invalid" }, upstreamFetch);
      const out = {};
      response.headers.forEach((v, k) => {
        if (k !== "set-cookie") {
          out[k] = v;
        }
      });
      const cookies = response.headers.getSetCookie?.() ?? [];
      if (cookies.length) {
        out["set-cookie"] = cookies;
      }
      res.writeHead(response.status, out);
      res.end(Buffer.from(await response.arrayBuffer()));
    } catch (e) {
      res.writeHead(500, { "content-type": "application/json" });
      res.end(JSON.stringify({ error: "internal", message: String(e) }));
    }
  });
  await new Promise((r) => server.listen(port, "127.0.0.1", r));
  console.log(`mock ${upstream ? "upstream API" : selfHosted ? "API (self-hosted: the server's own cookie)" : "API (behind the Worker proxy)"} on http://127.0.0.1:${port}`);
  return server;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  await startMock();
}
