import { useEffect } from "react";
import { canManage } from "./api/types.ts";
import { Button, DownloadButton } from "./components/controls.tsx";
import { Lockup } from "./components/icon.tsx";
import { Bone, Card, EmptyState, PageHeader, RowsSkeleton } from "./components/page.tsx";
import { AccountPage } from "./pages/account.tsx";
import { AdminPage } from "./pages/admin.tsx";
import { AuditPage } from "./pages/audit.tsx";
import { BillingPage } from "./pages/billing.tsx";
import { MagicPage } from "./pages/magic.tsx";
import { MembersPage } from "./pages/members.tsx";
import { SetupPage, SetupSkeleton } from "./pages/setup.tsx";
import { SignInPage, SignInSkeleton } from "./pages/signin.tsx";
import { navigate, orgPath, parseRoute, safeNext, signinPath, useLocation } from "./router.ts";
import { useSession } from "./session.tsx";
import { Shell } from "./shell/shell.tsx";

const TITLES = { members: "Members", billing: "Billing", audit: "Audit log" } as const;

export function App() {
  const loc = useLocation();
  const session = useSession();
  const url = new URL(loc, location.origin);
  const route = parseRoute(url.pathname);

  // Where a route can't render as asked, replace it with the right one.
  const redirect = useRedirect(route, url, session);
  useEffect(() => {
    if (redirect) {
      navigate(redirect, { replace: true });
    }
  }, [redirect]);

  useEffect(() => {
    const org = route.name === "org" ? session.orgs.find((o) => o.id === route.orgId) : null;
    const page = route.name === "org" && route.section ? TITLES[route.section] : route.name === "account" ? "Profile" : route.name === "admin" ? "Server" : null;
    if (route.name !== "signin" && route.name !== "magic" && route.name !== "setup") {
      document.title = [page, org?.name, "Qubit"].filter(Boolean).join(" · ");
    }
  }, [route, session.orgs]);

  // An email link works on its own; everything else waits for the session, in the shape it'll take.
  if (route.name === "magic") {
    return (
      <MagicPage
        onSignedIn={async () => {
          await session.refresh();
        }}
      />
    );
  }
  if (session.status === "loading" || redirect) {
    const next = redirect ? parseRoute(new URL(redirect, location.origin).pathname).name : route.name;
    return next === "setup" ? <SetupSkeleton /> : next === "signin" ? <SignInSkeleton /> : <LoadingShell />;
  }
  if (route.name === "setup") {
    return <SetupPage />;
  }
  if (session.status === "error") {
    return (
      <Standalone>
        <EmptyState icon="alert-triangle" title="Can't reach Qubit" action={<Button tone="primary" onClick={() => location.reload()}>Retry</Button>} />
      </Standalone>
    );
  }
  if (route.name === "signin") {
    return (
      <SignInPage
        magicLink={session.server?.magic_link === true}
        onSignedIn={async () => {
          await session.refresh();
        }}
      />
    );
  }
  if (route.name === "notfound") {
    return <NotFound />;
  }
  if (route.name === "account") {
    return (
      <Shell orgId={null} active="profile">
        <AccountPage />
      </Shell>
    );
  }
  if (route.name === "admin") {
    return (
      <Shell orgId={null} active="admin">
        <AdminPage />
      </Shell>
    );
  }
  if (route.name === "orgs") {
    return (
      <Shell orgId={null} active="members">
        <PageHeader title="Organizations" />
        <Card>
          <EmptyState icon="building" title="No organizations" line="Create one in the Qubit app." action={<DownloadButton size="row" />} />
        </Card>
      </Shell>
    );
  }
  const org = session.orgs.find((o) => o.id === route.orgId);
  if (!org || !route.section) {
    return <NotFound />;
  }
  return (
    <Shell orgId={org.id} active={route.section}>
      {route.section === "members" ? <MembersPage key={org.id} org={org} /> : null}
      {route.section === "billing" ? <BillingPage key={org.id} org={org} /> : null}
      {route.section === "audit" ? <AuditPage key={org.id} org={org} /> : null}
    </Shell>
  );
}

function useRedirect(route: ReturnType<typeof parseRoute>, url: URL, session: ReturnType<typeof useSession>): string | null {
  if (session.status === "loading" || session.status === "error") {
    return null;
  }
  const signedIn = session.status === "signed-in";
  // The setup wizard and an email link run on their own; a fresh server sends everything else to
  // the wizard.
  if (route.name === "setup" || route.name === "magic") {
    return null;
  }
  if (session.server?.setup_needed) {
    return "/setup";
  }
  if (route.name === "signin") {
    if (!signedIn) {
      return null;
    }
    const next = url.searchParams.get("next");
    if (next === "billing") {
      const first = session.orgs.find((o) => canManage(o.my_role)) ?? session.orgs[0];
      return first ? orgPath(first.id, session.billing ? "billing" : "members") : "/orgs";
    }
    return safeNext(next) ?? (session.orgs[0] ? orgPath(session.orgs[0].id) : "/orgs");
  }
  if (route.name === "notfound") {
    return null;
  }
  if (!signedIn) {
    return signinPath(url.pathname + url.search);
  }
  if (route.name === "admin" && !session.account?.is_admin) {
    return "/orgs";
  }
  if (route.name === "orgs" && session.orgs[0]) {
    return orgPath(session.orgs[0].id);
  }
  if (route.name === "org") {
    const org = session.orgs.find((o) => o.id === route.orgId);
    if (!org) {
      return null;
    }
    if (!route.section) {
      return orgPath(org.id, "members");
    }
    if (route.section === "billing" && !session.billing) {
      return orgPath(org.id, "members");
    }
    if (route.section === "audit" && !canManage(org.my_role)) {
      return orgPath(org.id, "members");
    }
  }
  return null;
}

/** The dashboard's frame in bones while the session loads: top bar, sidebar groups, a page of rows. */
function LoadingShell() {
  const groups = [
    { title: 96, rows: [64, 52, 70] },
    { title: 58, rows: [54] },
  ];
  return (
    <div className="app" aria-busy="true" aria-label="Loading">
      <header className="topbar">
        <div className="topbar-left">
          <span className="brand">
            <Lockup height={22} />
          </span>
          <Bone w={132} h={30} round />
        </div>
        <div className="topbar-right">
          <span className="mobile-only">
            <Bone w={28} h={28} round />
          </span>
          <Bone w={28} h={28} round />
          <Bone w={28} h={28} round />
        </div>
      </header>
      <div className="bento">
        <nav className="sidebar pane" aria-hidden="true">
          {groups.map((g, gi) => (
            <div key={gi} className="nav-group">
              <span className="nav-group-title">
                <Bone w={g.title} h={11} />
              </span>
              <div className="nav-rows">
                {g.rows.map((w, i) => (
                  <span key={i} className="nav-row">
                    <Bone w={13} h={13} />
                    <Bone w={w} h={9} />
                  </span>
                ))}
              </div>
            </div>
          ))}
        </nav>
        <main className="content pane">
          <header className="page-header">
            <Bone w={140} h={22} />
            <Bone w={84} h={30} round />
          </header>
          <Card>
            <RowsSkeleton rows={5} />
          </Card>
        </main>
      </div>
    </div>
  );
}

function Standalone({ children }: { children: React.ReactNode }) {
  return (
    <div className="standalone">
      <a href="/" className="standalone-brand" aria-label="Qubit home">
        <Lockup height={26} />
      </a>
      {children}
    </div>
  );
}

function NotFound() {
  return (
    <Standalone>
      <EmptyState
        icon="world"
        title="Page not found"
        line="This page doesn’t exist."
        action={
          <Button tone="primary" onClick={() => navigate("/orgs")}>
            Dashboard
          </Button>
        }
      />
    </Standalone>
  );
}
