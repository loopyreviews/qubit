// What a self-hosted qubit-server does when it serves the dashboard itself (no Node proxy), per the
// admin-setup contract: answers to /auth/login, /auth/magic/finish and /setup/account set the
// HttpOnly qubit_session cookie (and drop `token` from the JSON) when the request carries
// X-Qubit-Web: 1; the cookie is the session for reads, and for writes that carry X-Qubit-Web: 1
// from the same origin. Dev only.
const COOKIE = "qubit_session";
const SESSION_PATHS = new Set(["/api/v1/auth/login", "/api/v1/auth/magic/finish", "/api/v1/setup/account"]);

export async function selfHostedApi(request, api) {
  const url = new URL(request.url);
  const method = request.method.toUpperCase();
  const web = request.headers.get("x-qubit-web") === "1";
  const unsafe = method !== "GET" && method !== "HEAD";
  const sameOrigin = request.headers.get("origin") === url.origin;

  const headers = new Headers(request.headers);
  headers.delete("cookie");
  const token = /(?:^|;\s*)qubit_session=([^;]+)/.exec(request.headers.get("cookie") ?? "")?.[1];
  if (token && !headers.has("authorization") && (!unsafe || (web && sameOrigin))) {
    headers.set("authorization", `Bearer ${token}`);
  }
  const body = unsafe ? await request.arrayBuffer() : undefined;
  const res = await api(new Request(request.url, { method, headers, body }));

  const out = new Headers({ "content-type": res.headers.get("content-type") ?? "application/json", "cache-control": "no-store" });
  if (web && SESSION_PATHS.has(url.pathname) && method === "POST" && res.status === 200) {
    const json = await res.json();
    const expires = new Date(json.expires_at).toUTCString();
    out.append("set-cookie", `${COOKIE}=${json.token}; HttpOnly; Secure; SameSite=Lax; Path=/; Expires=${expires}`);
    delete json.token;
    return new Response(JSON.stringify(json), { status: 200, headers: out });
  }
  if (url.pathname === "/api/v1/auth/logout" || (res.status === 401 && token)) {
    out.append("set-cookie", `${COOKIE}=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0`);
  }
  return new Response(await res.arrayBuffer(), { status: res.status, headers: out });
}
