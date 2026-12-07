import { type NextRequest, NextResponse } from "next/server";

// Every request but static files passes through here first:
// - www.usequbit.app and docs.usequbit.app redirect (301) to https://usequbit.app (plain HTTP is
//   the gateway's to redirect: Next can't tell an http request from one that lacks X-Forwarded-Proto,
//   so redirecting here could loop);
// - the dashboard's routes all render one page (/dashboard-app), so the SPA never remounts;
// - an agent that asks for text/markdown gets the page's Markdown copy (/md/...);
// - each page gets a Content-Security-Policy with a fresh nonce for Next's inline scripts.

const APEX = "usequbit.app";

// Paths the dashboard SPA renders. Its own router (src/dashboard/router.ts) takes it from there.
export const APP_ROUTES =
  /^\/(setup|admin|signin(\/magic)?|account|orgs(\/[A-Za-z0-9-]{1,64}(\/(members|billing|audit))?)?)\/?$/;

const dev = process.env.NODE_ENV !== "production";

function csp(nonce: string, app: boolean) {
  return [
    "default-src 'none'",
    "img-src 'self' data: blob:",
    // The dashboard runs Argon2id (WebAssembly) in a Web Worker.
    `script-src 'self' 'nonce-${nonce}' 'strict-dynamic'${app ? " 'wasm-unsafe-eval'" : ""}${dev ? " 'unsafe-eval'" : ""}`,
    app ? "worker-src 'self' blob:" : "",
    `connect-src 'self'${dev ? " ws: wss:" : ""}`,
    `style-src 'self' ${dev ? "'unsafe-inline'" : `'nonce-${nonce}'`}`,
    "font-src 'self'",
    "manifest-src 'self'",
    "base-uri 'none'",
    "form-action 'self'",
    "frame-ancestors 'none'",
    dev ? "" : "upgrade-insecure-requests",
  ]
    .filter(Boolean)
    .join("; ");
}

export function proxy(request: NextRequest) {
  const url = request.nextUrl.clone();
  const host = (request.headers.get("host") ?? "").split(":")[0];

  if (host === `www.${APEX}` || host === `docs.${APEX}`) {
    // Set the path on a fixed origin: parsing it as a URL would make //evil.example/x a host.
    const to = new URL(`https://${APEX}`);
    to.pathname = host !== `docs.${APEX}` ? url.pathname : url.pathname === "/" ? "/docs" : `/docs${url.pathname}`;
    to.search = url.search;
    return NextResponse.redirect(to, 301);
  }

  const path = url.pathname;
  if (path.startsWith("/api/")) {
    const response = NextResponse.next();
    response.headers.set("Content-Security-Policy", "default-src 'none'; frame-ancestors 'none'");
    return response;
  }

  // Internal routes only answer through the rewrites below.
  if (path === "/dashboard-app" || path.startsWith("/dashboard-app/") || path === "/md" || path.startsWith("/md/")) {
    url.pathname = "/_not-found";
    return NextResponse.rewrite(url, { status: 404 });
  }

  const app = APP_ROUTES.test(path);
  const nonce = Buffer.from(crypto.randomUUID()).toString("base64");
  const policy = csp(nonce, app);
  const headers = new Headers(request.headers);
  headers.set("x-nonce", nonce);
  headers.set("Content-Security-Policy", policy);

  let response: NextResponse;
  if (app) {
    url.pathname = "/dashboard-app";
    response = NextResponse.rewrite(url, { request: { headers } });
  } else if ((request.headers.get("accept") ?? "").includes("text/markdown") && !path.includes(".")) {
    url.pathname = path === "/" ? "/md" : `/md${path.replace(/\/$/, "")}`;
    response = NextResponse.rewrite(url);
  } else {
    response = NextResponse.next({ request: { headers } });
  }
  response.headers.set("Content-Security-Policy", policy);
  response.headers.set("Vary", "Accept");
  return response;
}

export const config = {
  matcher: [
    {
      source: "/((?!_next/static|_next/image|favicon|icon.svg|apple-touch-icon|robots.txt).*)",
      missing: [
        { type: "header", key: "next-router-prefetch" },
        { type: "header", key: "purpose", value: "prefetch" },
      ],
    },
  ],
};
