// Proxies the dashboard's /api/* calls to the Qubit server (API_ORIGIN) and keeps the session
// token out of the browser: login answers set an HttpOnly cookie, every other call turns that
// cookie back into a bearer token. Shared by the Worker and the local mock dev server, so it
// only uses standard fetch/Request/Response APIs.

export const SESSION_COOKIE = "qubit_session";
// Readable by the site's pages (no HttpOnly) and holding no secret: only "1", so the header can
// show Dashboard and ask who is signed in without making every visitor call the API.
export const SIGNED_IN_COOKIE = "qubit_signed_in";
// For sessions that began before the marker existed; a stale marker costs one 401, which clears it.
const SIGNED_IN_MAX_AGE = 30 * 24 * 60 * 60;
export const DEFAULT_API_ORIGIN = "https://cloud.usequbit.app";

// Account creation, recovery and vault sync need the app's own cryptography; the web only manages.
// First-run setup (/setup/*) is for self-hosted servers, which serve the dashboard themselves;
// Qubit Cloud never needs it.
const BLOCKED_EXACT = new Set(["/api/v1/auth/register", "/api/v1/sync/push", "/api/v1/sync/pull"]);
const BLOCKED_PREFIX = ["/api/v1/auth/recover/", "/api/v1/setup/"];

// Answers that carry a new session token: it goes into the HttpOnly cookie, never to the page.
const SESSION_PATHS = new Set(["/api/v1/auth/login", "/api/v1/auth/magic/finish"]);

// Only these request headers reach the server; cookies and the browser's Authorization never do.
const FORWARD_HEADERS = ["content-type", "accept", "accept-language", "user-agent"];

// Response headers worth passing back; Set-Cookie from upstream is always dropped.
const RETURN_HEADERS = ["content-type", "retry-after", "www-authenticate"];

const MAX_BODY = 1024 * 1024;

// Session tokens are `qbs_` plus URL-safe base64; anything else is never put in a cookie.
const COOKIE_SAFE = /^[A-Za-z0-9._~+/=-]+$/;

export async function proxyApi(request, env, fetchImpl = fetch) {
  const url = new URL(request.url);
  const path = url.pathname;
  const method = request.method.toUpperCase();

  if (!isCleanPath(path)) {
    return deny(400, "bad_request", "Malformed path.");
  }
  if (isBlocked(path)) {
    return deny(403, "forbidden", "Not available on the web. Use the Qubit app.");
  }
  const csrf = checkCsrf(request, url.origin, method);
  if (csrf) {
    return csrf;
  }

  const upstreamUrl = new URL(path + url.search, apiOrigin(env));
  const headers = new Headers();
  for (const name of FORWARD_HEADERS) {
    const value = request.headers.get(name);
    if (value) {
      headers.set(name, value);
    }
  }
  const token = readCookie(request.headers.get("cookie"), SESSION_COOKIE);
  const isLogin = SESSION_PATHS.has(path);
  if (token && !isLogin) {
    headers.set("authorization", `Bearer ${token}`);
  }
  const clientIp = request.headers.get("cf-connecting-ip");
  if (clientIp) {
    headers.set("x-forwarded-for", clientIp);
  }

  let body;
  if (method !== "GET" && method !== "HEAD") {
    body = await request.arrayBuffer();
    if (body.byteLength > MAX_BODY) {
      return deny(413, "bad_request", "Request too large.");
    }
  }

  let upstream;
  try {
    upstream = await fetchImpl(upstreamUrl.toString(), { method, headers, body, redirect: "manual" });
  } catch {
    return deny(502, "internal", "Can't reach the Qubit server.");
  }

  const out = new Headers({ "Cache-Control": "no-store" });
  for (const name of RETURN_HEADERS) {
    const value = upstream.headers.get(name);
    if (value) {
      out.set(name, value);
    }
  }

  if (isLogin && method === "POST" && upstream.status === 200) {
    return loginResponse(upstream, out);
  }

  const response = new Response(method === "HEAD" ? null : upstream.body, { status: upstream.status, headers: out });
  if (path === "/api/v1/auth/logout" || upstream.status === 401) {
    response.headers.append("Set-Cookie", clearCookie());
    response.headers.append("Set-Cookie", clearSignedIn());
  } else if (token && upstream.ok && readCookie(request.headers.get("cookie"), SIGNED_IN_COOKIE) !== "1") {
    response.headers.append("Set-Cookie", `${SIGNED_IN_COOKIE}=1; Secure; SameSite=Lax; Path=/; Max-Age=${SIGNED_IN_MAX_AGE}`);
  }
  return response;
}

async function loginResponse(upstream, out) {
  let json;
  try {
    json = await upstream.json();
  } catch {
    return deny(502, "internal", "Unexpected answer from the Qubit server.");
  }
  const { token, expires_at: expiresAt } = json ?? {};
  const expires = new Date(expiresAt);
  if (typeof token !== "string" || !COOKIE_SAFE.test(token) || Number.isNaN(expires.getTime())) {
    return deny(502, "internal", "Unexpected answer from the Qubit server.");
  }
  delete json.token;
  out.set("content-type", "application/json");
  out.append("Set-Cookie", sessionCookie(token, expires));
  out.append("Set-Cookie", `${SIGNED_IN_COOKIE}=1; Secure; SameSite=Lax; Path=/; Expires=${expires.toUTCString()}`);
  return new Response(JSON.stringify(json), { status: 200, headers: out });
}

// State-changing calls need the dashboard's own header and an Origin equal to the site's, so a
// form post or fetch from another site never rides the session cookie.
function checkCsrf(request, siteOrigin, method) {
  const origin = request.headers.get("origin");
  const fetchSite = request.headers.get("sec-fetch-site");
  const safe = method === "GET" || method === "HEAD";
  if (safe) {
    if (origin && origin !== siteOrigin) {
      return deny(403, "forbidden", "Cross-site request refused.");
    }
    return null;
  }
  if (request.headers.get("x-qubit-web") !== "1") {
    return deny(403, "forbidden", "Missing X-Qubit-Web header.");
  }
  if (origin !== siteOrigin) {
    return deny(403, "forbidden", "Cross-site request refused.");
  }
  if (fetchSite && fetchSite !== "same-origin") {
    return deny(403, "forbidden", "Cross-site request refused.");
  }
  return null;
}

function isCleanPath(path) {
  return !/\/\/|\\|%2f|%5c|%2e|\/\.\.?(\/|$)/i.test(path);
}

function isBlocked(path) {
  const p = path.replace(/\/+$/, "");
  return BLOCKED_EXACT.has(p) || BLOCKED_PREFIX.some((prefix) => (p + "/").startsWith(prefix));
}

function apiOrigin(env) {
  const raw = env?.API_ORIGIN || DEFAULT_API_ORIGIN;
  return new URL(raw).origin;
}

export function readCookie(header, name) {
  if (!header) {
    return null;
  }
  for (const part of header.split(";")) {
    const i = part.indexOf("=");
    if (i > 0 && part.slice(0, i).trim() === name) {
      const value = part.slice(i + 1).trim();
      return COOKIE_SAFE.test(value) ? value : null;
    }
  }
  return null;
}

function sessionCookie(token, expires) {
  return `${SESSION_COOKIE}=${token}; HttpOnly; Secure; SameSite=Lax; Path=/; Expires=${expires.toUTCString()}`;
}

function clearCookie() {
  return `${SESSION_COOKIE}=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0`;
}

function clearSignedIn() {
  return `${SIGNED_IN_COOKIE}=; Secure; SameSite=Lax; Path=/; Max-Age=0`;
}

function deny(status, error, message) {
  return new Response(JSON.stringify({ error, message }), {
    status,
    headers: { "content-type": "application/json", "Cache-Control": "no-store" },
  });
}
