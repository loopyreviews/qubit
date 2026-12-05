// A tiny history router: the dashboard has a handful of routes, so no router library.
import { useSyncExternalStore } from "react";

export type Route =
  | { name: "signin" }
  | { name: "magic" }
  | { name: "setup" }
  | { name: "admin" }
  | { name: "account" }
  | { name: "orgs" }
  | { name: "org"; orgId: string; section: OrgSection | null }
  | { name: "notfound" };

export type OrgSection = "members" | "billing" | "audit";

const listeners = new Set<() => void>();

function emit() {
  for (const l of listeners) {
    l();
  }
}

window.addEventListener("popstate", emit);

function subscribe(l: () => void) {
  listeners.add(l);
  return () => listeners.delete(l);
}

const snapshot = () => location.pathname + location.search;

export function useLocation(): string {
  return useSyncExternalStore(subscribe, snapshot);
}

export function navigate(to: string, opts: { replace?: boolean } = {}) {
  if (to === snapshot()) {
    return;
  }
  if (opts.replace) {
    history.replaceState(null, "", to);
  } else {
    history.pushState(null, "", to);
  }
  window.scrollTo(0, 0);
  emit();
}

export function parseRoute(pathname: string): Route {
  const p = pathname.replace(/\/+$/, "") || "/";
  if (p === "/signin") {
    return { name: "signin" };
  }
  if (p === "/signin/magic") {
    return { name: "magic" };
  }
  if (p === "/setup") {
    return { name: "setup" };
  }
  if (p === "/admin") {
    return { name: "admin" };
  }
  if (p === "/account") {
    return { name: "account" };
  }
  if (p === "/orgs" || p === "/") {
    return { name: "orgs" };
  }
  const m = /^\/orgs\/([A-Za-z0-9-]{1,64})(?:\/(members|billing|audit))?$/.exec(p);
  if (m) {
    return { name: "org", orgId: m[1], section: (m[2] as OrgSection | undefined) ?? null };
  }
  return { name: "notfound" };
}

export function orgPath(orgId: string, section: OrgSection = "members") {
  return `/orgs/${orgId}/${section}`;
}

// Only same-site paths are followed after signing in, never another origin.
export function safeNext(next: string | null): string | null {
  if (!next || !next.startsWith("/") || next.startsWith("//") || next.includes("\\")) {
    return null;
  }
  return next;
}

export function signinPath(next?: string) {
  return next ? `/signin?next=${encodeURIComponent(next)}` : "/signin";
}
