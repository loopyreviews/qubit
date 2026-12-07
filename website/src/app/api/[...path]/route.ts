// The dashboard's API calls go to the Qubit server through server/api-proxy.js: it pins the
// session cookie, strips client headers and checks Origin against this request's own origin.
import { proxyApi } from "../../../../server/api-proxy.js";

export const dynamic = "force-dynamic";

const env = { API_ORIGIN: process.env.API_ORIGIN };

// TLS ends at the edge, so Next sees http://<bind address>. The origin the browser used is https
// (unless the edge says otherwise) on the Host it sent.
function publicRequest(request: Request): Request {
  const url = new URL(request.url);
  const proto = request.headers.get("x-forwarded-proto") === "http" ? "http" : "https";
  const host = request.headers.get("host") ?? url.host;
  const target = new URL(url.pathname + url.search, `${proto}://${host}`);
  return new Request(target, {
    method: request.method,
    headers: request.headers,
    body: request.body,
    // @ts-expect-error: Node's fetch needs duplex for a streamed body.
    duplex: "half",
  });
}

async function handle(request: Request): Promise<Response> {
  return proxyApi(publicRequest(request), env);
}

export { handle as GET, handle as POST, handle as PUT, handle as PATCH, handle as DELETE, handle as HEAD, handle as OPTIONS };
