// Every call goes to the same origin: on usequbit.app the Worker proxy turns the HttpOnly session
// cookie into a bearer token; a self-hosted server reads the cookie itself. The dashboard never
// sees a session token.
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

/** Fired when the server answers 401 to a signed-in request; the session provider signs out. */
export const SESSION_ENDED = "qubit:session-ended";

// A 401 from these is an answer for the screen that asked (wrong password, used link, bad setup
// token), not an expired session.
const NO_REDIRECT = new Set([
  "/auth/prelogin",
  "/auth/login",
  "/auth/logout",
  "/auth/magic/start",
  "/auth/magic/finish",
  "/setup/check",
  "/setup/account",
  "/server",
  "/account",
]);

// X-Qubit-Web goes on every call: the site's proxy and a self-hosted server (which serves the
// dashboard itself) both key the session cookie and their CSRF check on it.
export async function api<T>(path: string, init: { method?: string; body?: unknown; headers?: Record<string, string> } = {}): Promise<T> {
  const method = init.method ?? "GET";
  const headers: Record<string, string> = { ...init.headers, Accept: "application/json", "X-Qubit-Web": "1" };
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
  if (res.status === 401 && !NO_REDIRECT.has(path) && !location.pathname.startsWith("/signin") && location.pathname !== "/setup") {
    // The session ended: drop it first, or the sign-in page would send a "signed-in" visitor back.
    window.dispatchEvent(new Event(SESSION_ENDED));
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
