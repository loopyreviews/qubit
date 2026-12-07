// usequbit.app's web server: the marketing site and the dashboard from ./dist, with the dashboard's
// /api/* calls proxied to the Qubit server (server/api-proxy.js). It runs in the cluster behind the
// gateway, which terminates TLS and redirects plain HTTP; server/worker.js holds every routing,
// header and caching rule, so this file only adapts Node's HTTP server to it and serves files.
//
//   PORT        listen port (8080)
//   API_ORIGIN  the Qubit server, e.g. http://qubit-cloud.qubit.svc.cluster.local:8787
//   DIST        the built site (./dist next to this file)
//
// No dependencies: plain Node (fetch, Request and Response are built in).

import { createReadStream } from "node:fs";
import { stat } from "node:fs/promises";
import { createServer } from "node:http";
import { dirname, extname, join, normalize } from "node:path";
import { Readable } from "node:stream";
import { fileURLToPath } from "node:url";
import site from "./server/worker.js";

const HERE = dirname(fileURLToPath(import.meta.url));
const DIST = process.env.DIST ?? join(HERE, "dist");
const PORT = Number(process.env.PORT ?? 8080);
const MAX_BODY = 2 * 1024 * 1024;

const TYPES = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json",
  ".txt": "text/plain; charset=utf-8",
  ".md": "text/markdown; charset=utf-8",
  ".xml": "application/xml",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".webp": "image/webp",
  ".ico": "image/x-icon",
  ".woff2": "font/woff2",
  ".wasm": "application/wasm",
};

async function file(path) {
  try {
    const s = await stat(path);
    return s.isFile() ? { path, size: s.size } : null;
  } catch {
    return null;
  }
}

function fileResponse(f, status, method) {
  const headers = { "Content-Type": TYPES[extname(f.path)] ?? "application/octet-stream", "Content-Length": String(f.size) };
  const body = method === "HEAD" ? null : Readable.toWeb(createReadStream(f.path));
  return new Response(body, { status, headers });
}

// What Cloudflare's asset binding did: /x serves x, x.html or x/index.html, and /x/ serves
// x/index.html or x.html (Astro writes /blog as blog.html); anything else is the
// site's 404 page with status 404.
const ASSETS = {
  async fetch(request) {
    const url = new URL(request.url);
    let path;
    try {
      path = decodeURIComponent(url.pathname);
    } catch {
      path = "/";
    }
    const rel = normalize(path).replace(/^(\.\.[/\\])+/, "");
    if (rel.includes("\0") || rel.split(/[/\\]/).includes("..")) {
      return fileResponse(await file(join(DIST, "404.html")), 404, request.method);
    }
    const base = join(DIST, rel);
    const candidates = rel.endsWith("/")
      ? [join(base, "index.html"), `${base.replace(/[/\\]+$/, "")}.html`]
      : [base, `${base}.html`, join(base, "index.html")];
    for (const c of candidates) {
      const f = await file(c);
      if (f) {
        return fileResponse(f, 200, request.method);
      }
    }
    return fileResponse(await file(join(DIST, "404.html")), 404, request.method);
  },
};

const env = { ASSETS, API_ORIGIN: process.env.API_ORIGIN };

async function toRequest(req) {
  // TLS ends at the gateway; the site is only ever served over https.
  const proto = req.headers["x-forwarded-proto"] === "http" ? "http" : "https";
  const url = new URL(req.url, `${proto}://${req.headers.host ?? "usequbit.app"}`);
  const headers = new Headers();
  for (const [k, v] of Object.entries(req.headers)) {
    if (k.startsWith(":")) continue;
    headers.set(k, Array.isArray(v) ? v.join(", ") : v);
  }
  let body;
  if (req.method !== "GET" && req.method !== "HEAD") {
    const chunks = [];
    let size = 0;
    for await (const c of req) {
      size += c.length;
      if (size > MAX_BODY) throw Object.assign(new Error("body too large"), { status: 413 });
      chunks.push(c);
    }
    body = Buffer.concat(chunks);
  }
  return new Request(url, { method: req.method, headers, body });
}

async function send(res, response) {
  const headers = {};
  response.headers.forEach((v, k) => {
    if (k !== "set-cookie") headers[k] = v;
  });
  const cookies = response.headers.getSetCookie();
  if (cookies.length) headers["set-cookie"] = cookies;
  res.writeHead(response.status, headers);
  if (response.body) {
    for await (const chunk of response.body) res.write(chunk);
  }
  res.end();
}

const server = createServer(async (req, res) => {
  if (req.url === "/healthz") {
    res.writeHead(200, { "Content-Type": "text/plain" }).end("ok");
    return;
  }
  try {
    await send(res, await site.fetch(await toRequest(req), env));
  } catch (e) {
    const status = e.status ?? 500;
    if (status === 500) console.error(e);
    if (!res.headersSent) res.writeHead(status, { "Content-Type": "text/plain" });
    res.end(status === 413 ? "Request too large" : "Something went wrong");
  }
});

server.keepAliveTimeout = 65_000;
server.listen(PORT, () => console.log(`usequbit.app on :${PORT}, API ${env.API_ORIGIN ?? "(default)"}`));

// The pod is taken out of the Service first (preStop sleep); then finish what's in flight.
process.on("SIGTERM", () => {
  server.close(() => process.exit(0));
  setTimeout(() => process.exit(0), 10_000).unref();
});
