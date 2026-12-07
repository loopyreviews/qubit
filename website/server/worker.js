// The site's request handler (run by server.mjs): serves the static site and the dashboard SPA from
// ./dist with security and cache headers, and
// proxies the dashboard's /api/* calls to the Qubit server (see api-proxy.js).
// www.usequbit.app and plain HTTP redirect (301) to https://usequbit.app.

import { proxyApi } from "./api-proxy.js";

const APEX = "usequbit.app";

const SECURITY_HEADERS = {
  "Strict-Transport-Security": "max-age=31536000",
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "strict-origin-when-cross-origin",
  "X-Frame-Options": "DENY",
  "Cross-Origin-Opener-Policy": "same-origin",
  "Permissions-Policy": "camera=(), microphone=(), geolocation=(), payment=(), usb=()",
  "Content-Security-Policy": [
    "default-src 'none'",
    "img-src 'self' data:",
    "script-src 'self'",
    // site.js asks /api/v1/account who is signed in, for the header's avatar.
    "connect-src 'self'",
    "style-src 'self'",
    "font-src 'self'",
    "base-uri 'none'",
    "form-action 'none'",
    "frame-ancestors 'none'",
    "upgrade-insecure-requests",
  ].join("; "),
};

// The dashboard also calls the API, runs Argon2id (WebAssembly) in a Web Worker and sends people
// to Stripe by navigation (which CSP does not restrict).
const APP_CSP = [
  "default-src 'none'",
  "img-src 'self' data:",
  "script-src 'self' 'wasm-unsafe-eval'",
  "worker-src 'self'",
  "connect-src 'self'",
  "style-src 'self'",
  "font-src 'self'",
  "base-uri 'none'",
  "form-action 'none'",
  "frame-ancestors 'none'",
  "upgrade-insecure-requests",
].join("; ");

// Paths the SPA renders; each gets the app's HTML. Anything else under them is a 404.
const APP_ROUTES = /^\/(setup|admin|signin(\/magic)?|account|orgs(\/[A-Za-z0-9-]{1,64}(\/(members|billing|audit))?)?)\/?$/;
const APP_HTML = "/app";

// Files under /assets/ (Astro) and /app-assets/ (Vite) carry a content hash in their name.
const IMMUTABLE = "public, max-age=31536000, immutable";
const HTML = "public, max-age=0, must-revalidate";
const OTHER = "public, max-age=86400";

export default {
  async fetch(request, env) {
    const url = new URL(request.url);

    if (url.hostname === `www.${APEX}` || url.protocol === "http:") {
      url.protocol = "https:";
      if (url.hostname === `www.${APEX}`) url.hostname = APEX;
      return new Response(null, {
        status: 301,
        headers: { Location: url.toString(), ...SECURITY_HEADERS },
      });
    }

    if (url.pathname.startsWith("/api/")) {
      return withSecurity(await proxyApi(request, env), APP_CSP);
    }

    const isApp = APP_ROUTES.test(url.pathname);
    if (!isApp && wantsMarkdown(request)) {
      const markdown = await markdownOf(url, request, env);
      if (markdown) {
        return markdown;
      }
    }
    const assetRequest = isApp ? new Request(new URL(APP_HTML, url), request) : request;
    const asset = await env.ASSETS.fetch(assetRequest);
    const isAppAsset = url.pathname.startsWith("/app-assets/");
    const response = withSecurity(new Response(asset.body, asset), isApp || isAppAsset ? APP_CSP : null);

    const type = response.headers.get("Content-Type") ?? "";
    const hashed = url.pathname.startsWith("/assets/") || isAppAsset;
    if (hashed && response.status === 200) {
      response.headers.set("Cache-Control", IMMUTABLE);
    } else if (type.startsWith("text/html")) {
      response.headers.set("Content-Type", "text/html; charset=utf-8");
      response.headers.set("Cache-Control", HTML);
      response.headers.set("Vary", "Accept");
    } else if (response.status === 200) {
      response.headers.set("Cache-Control", OTHER);
    }
    return response;
  },
};

// An agent that asks for text/markdown (Accept) gets the page's Markdown copy (the Astro build writes
// <page>.md beside each landing page and post, and index.md for /); a page without one stays HTML.
function wantsMarkdown(request) {
  return (request.headers.get("Accept") ?? "").includes("text/markdown");
}

async function markdownOf(url, request, env) {
  const isPage = !url.pathname.includes(".") && !url.pathname.startsWith("/app-assets/");
  if (!isPage) return null;
  const path = url.pathname === "/" ? "/index.md" : `${url.pathname.replace(/\/$/, "")}.md`;
  const asset = await env.ASSETS.fetch(new Request(new URL(path, url), { method: request.method }));
  if (asset.status !== 200) return null;
  const response = withSecurity(new Response(asset.body, asset), null);
  response.headers.set("Content-Type", "text/markdown; charset=utf-8");
  response.headers.set("Cache-Control", HTML);
  response.headers.set("Vary", "Accept");
  return response;
}

function withSecurity(response, csp) {
  for (const [name, value] of Object.entries(SECURITY_HEADERS)) {
    response.headers.set(name, value);
  }
  if (csp) {
    response.headers.set("Content-Security-Policy", csp);
  }
  return response;
}
