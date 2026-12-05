// Every call goes to the same-origin Worker proxy, which turns the HttpOnly session cookie into a
// bearer token. The X-Qubit-Web header is the proxy's CSRF check for state-changing calls.
import { navigate, signinPath } from "../router.ts";

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

const NO_REDIRECT = new Set(["/auth/prelogin", "/auth/login", "/auth/logout", "/server", "/account"]);

export async function api<T>(path: string, init: { method?: string; body?: unknown } = {}): Promise<T> {
  const method = init.method ?? "GET";
  const headers: Record<string, string> = { Accept: "application/json", "X-Qubit-Web": "1" };
  let body: string | undefined;
  if (init.body !== undefined) {
    headers["Content-Type"] = "application/json";
    body = JSON.stringify(init.body);
  }

  let res: Response;
  try {
    res = await fetch(`/api/v1${path}`, { method, headers, body, credentials: "same-origin" });
  } catch {
    throw new ApiError(0, "network", "Can't reach Qubit. Check your connection.");
  }

  if (res.ok) {
    const text = await res.text();
    return (text ? JSON.parse(text) : null) as T;
  }

  let code = "internal";
  let message = `Request failed (${res.status}).`;
  try {
    const err = (await res.json()) as { error?: string; message?: string };
    code = err.error ?? code;
    message = err.message ?? message;
  } catch {
    // Non-JSON error page from somewhere in between; keep the generic message.
  }
  if (res.status === 401 && !NO_REDIRECT.has(path) && location.pathname !== "/signin") {
    navigate(signinPath(location.pathname + location.search), { replace: true });
  }
  throw new ApiError(res.status, code, sentence(message));
}

function sentence(s: string) {
  const t = s.trim();
  if (!t) {
    return t;
  }
  const first = t[0].toUpperCase() + t.slice(1);
  return /[.!?]$/.test(first) ? first : `${first}.`;
}

export function errorMessage(e: unknown): string {
  return e instanceof ApiError ? e.message : "Something went wrong.";
}
