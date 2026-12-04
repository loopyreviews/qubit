// Serves the static site from ./dist with security and cache headers.
// www.usequbit.app and plain HTTP redirect (301) to https://usequbit.app.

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
    "style-src 'self'",
    "font-src 'self'",
    "base-uri 'none'",
    "form-action 'none'",
    "frame-ancestors 'none'",
    "upgrade-insecure-requests",
  ].join("; "),
};

// Files under /assets/ carry a content hash in their name (see build.mjs).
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

    const asset = await env.ASSETS.fetch(request);
    const response = new Response(asset.body, asset);
    for (const [name, value] of Object.entries(SECURITY_HEADERS)) {
      response.headers.set(name, value);
    }

    const type = response.headers.get("Content-Type") ?? "";
    if (url.pathname.startsWith("/assets/") && response.status === 200) {
      response.headers.set("Cache-Control", IMMUTABLE);
    } else if (type.startsWith("text/html")) {
      response.headers.set("Content-Type", "text/html; charset=utf-8");
      response.headers.set("Cache-Control", HTML);
    } else if (response.status === 200) {
      response.headers.set("Cache-Control", OTHER);
    }
    return response;
  },
};
