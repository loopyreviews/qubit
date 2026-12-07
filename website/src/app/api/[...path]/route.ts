// The dashboard's API calls go to the Qubit server through server/api-proxy.js: it pins the
// session cookie, strips client headers and checks Origin against this request's own origin.
import { proxyApi } from "../../../../server/api-proxy.js";

export const dynamic = "force-dynamic";

const env = { API_ORIGIN: process.env.API_ORIGIN };

// api-proxy.js refuses bodies over 1 MB, but only after buffering them; stop reading here first so
// nobody can make the server hold a huge upload in memory.
const MAX_BODY = 1024 * 1024;

function tooLarge() {
  return new Response(JSON.stringify({ error: "bad_request", message: "Request too large." }), {
    status: 413,
    headers: { "content-type": "application/json", "Cache-Control": "no-store" },
  });
}

async function readBody(request: Request): Promise<Uint8Array | null | "too-large"> {
  if (!request.body) return null;
  if (Number(request.headers.get("content-length") ?? 0) > MAX_BODY) return "too-large";
  const chunks: Uint8Array[] = [];
  let size = 0;
  const reader = request.body.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > MAX_BODY) {
      await reader.cancel();
      return "too-large";
    }
    chunks.push(value);
  }
  const body = new Uint8Array(size);
  let at = 0;
  for (const c of chunks) {
    body.set(c, at);
    at += c.byteLength;
  }
  return body;
}

// TLS ends at the edge, so Next sees http://<bind address>. The origin the browser used is https
// (unless the edge says otherwise) on the Host it sent.
function publicUrl(request: Request): URL {
  const url = new URL(request.url);
  const proto = request.headers.get("x-forwarded-proto") === "http" ? "http" : "https";
  const host = request.headers.get("host") ?? url.host;
  return new URL(url.pathname + url.search, `${proto}://${host}`);
}

async function handle(request: Request): Promise<Response> {
  const body = await readBody(request);
  if (body === "too-large") return tooLarge();
  const forwarded = new Request(publicUrl(request), {
    method: request.method,
    headers: request.headers,
    body: body as BodyInit | null,
  });
  return proxyApi(forwarded, env);
}

export { handle as GET, handle as POST, handle as PUT, handle as PATCH, handle as DELETE, handle as HEAD, handle as OPTIONS };
