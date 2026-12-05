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
import { SetupPage } from "./pages/setup.tsx";
import { SignInPage } from "./pages/signin.tsx";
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

  if (session.status === "loading" || redirect) {
    return route.name === "signin" || route.name === "magic" || route.name === "setup" ? null : <LoadingShell />;
  }
  if (route.name === "setup") {
    return <SetupPage />;
  }
  if (route.name === "magic") {
    return (
      <MagicPage
        onSignedIn={async () => {
          await session.refresh();
        }}
      />
    );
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

function LoadingShell() {
  return (
    <div className="app">
      <header className="topbar">
        <div className="topbar-left">
          <Lockup height={22} />
        </div>
      </header>
      <div className="bento">
        <nav className="sidebar pane" aria-hidden="true">
          <div className="nav-group">
            <Bone w={90} h={12} />
            <Bone w={140} h={10} />
            <Bone w={120} h={10} />
          </div>
        </nav>
        <main className="content pane">
          <header className="page-header">
            <Bone w={140} h={22} />
          </header>
          <Card>
            <RowsSkeleton rows={4} />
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
