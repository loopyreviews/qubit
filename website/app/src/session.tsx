// Who is signed in, their organizations and what the server offers, loaded once at start.
import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from "react";
import { api, ApiError, SESSION_ENDED } from "./api/client.ts";
import type { Account, Org, ServerInfo } from "./api/types.ts";

export interface Session {
  status: "loading" | "signed-out" | "signed-in" | "error";
  server: ServerInfo | null;
  account: Account | null;
  orgs: Org[];
  billing: boolean;
  refresh: () => Promise<void>;
  signOut: () => Promise<void>;
}

const Ctx = createContext<Session | null>(null);

export function useSession(): Session {
  const s = useContext(Ctx);
  if (!s) {
    throw new Error("useSession outside SessionProvider");
  }
  return s;
}

export function SessionProvider({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<Session["status"]>("loading");
  const [server, setServer] = useState<ServerInfo | null>(null);
  const [account, setAccount] = useState<Account | null>(null);
  const [orgs, setOrgs] = useState<Org[]>([]);

  const refresh = useCallback(async () => {
    // Everything lands in one render: if the server info arrived after the status, a billing
    // route would briefly see billing off and redirect to Members.
    const info = api<ServerInfo>("/server").catch(() => null);
    try {
      const [acct, list, srv] = await Promise.all([api<Account>("/account"), api<Org[]>("/orgs"), info]);
      setServer(srv);
      setAccount(acct);
      setOrgs(list);
      setStatus("signed-in");
    } catch (e) {
      setServer(await info);
      setAccount(null);
      setOrgs([]);
      setStatus(e instanceof ApiError && e.status === 401 ? "signed-out" : "error");
    }
  }, []);

  const signOut = useCallback(async () => {
    try {
      await api("/auth/logout", { method: "POST" });
    } catch {
      // The proxy clears the cookie whatever the server answers.
    }
    setAccount(null);
    setOrgs([]);
    setStatus("signed-out");
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    const ended = () => {
      setAccount(null);
      setOrgs([]);
      setStatus("signed-out");
    };
    window.addEventListener(SESSION_ENDED, ended);
    return () => window.removeEventListener(SESSION_ENDED, ended);
  }, []);

  const value: Session = { status, server, account, orgs, billing: server?.billing === true, refresh, signOut };
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}
