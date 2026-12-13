// The signed-in frame, laid out like the Mac app's bento: a top bar on the page colour, then the
// sidebar pane and the content pane with 6px gutters (workspace.rs, ssh/sidebar.rs, views/topbar.rs).
import { useRef, useState, type ReactNode } from "react";
import { canManage, type Org } from "../api/types.ts";
import { Avatar, IconButton } from "../components/controls.tsx";
import { Icon, Lockup, type IconName } from "../components/icon.tsx";
import { Menu, MenuOption } from "../components/overlay.tsx";
import { useTheme } from "../lib/theme.ts";
import { displayName } from "../lib/format.ts";
import { navigate, orgPath, type OrgSection } from "../router.ts";
import { useSession } from "../session.tsx";

export type NavKey = OrgSection | "profile" | "admin";

interface NavItem {
  key: NavKey;
  label: string;
  icon: IconName;
  href: string;
  count?: string;
}

function useNav(org: Org | null): { title: string; items: NavItem[] }[] {
  const { billing, account } = useSession();
  const groups: { title: string; items: NavItem[] }[] = [];
  if (org) {
    const items: NavItem[] = [
      { key: "members", label: "Members", icon: "users", href: orgPath(org.id, "members"), count: String(org.member_count) },
    ];
    if (billing) {
      items.push({ key: "billing", label: "Billing", icon: "credit-card", href: orgPath(org.id, "billing") });
    }
    if (canManage(org.my_role)) {
      items.push({ key: "audit", label: "Audit log", icon: "history", href: orgPath(org.id, "audit") });
    }
    groups.push({ title: "Organization", items });
  }
  groups.push({ title: "Account", items: [{ key: "profile", label: "Profile", icon: "user", href: "/account" }] });
  if (account?.is_admin) {
    groups.push({ title: "Admin", items: [{ key: "admin", label: "Server", icon: "server", href: "/admin" }] });
  }
  return groups;
}

function go(e: React.MouseEvent, href: string) {
  if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) {
    return;
  }
  e.preventDefault();
  navigate(href);
}

const ROW_H = 28;
const ROW_GAP = 1.5;

function Sidebar({ org, active }: { org: Org | null; active: NavKey }) {
  const groups = useNav(org);
  return (
    <nav className="sidebar pane" aria-label="Dashboard">
      {groups.map((g) => {
        const idx = g.items.findIndex((i) => i.key === active);
        return (
          <div key={g.title} className="nav-group">
            <h2 className="nav-group-title">{g.title}</h2>
            <div className="nav-rows">
              {idx >= 0 ? <span className="nav-pill" style={{ transform: `translateY(${idx * (ROW_H + ROW_GAP)}px)` }} /> : null}
              {g.items.map((item) => (
                <a
                  key={item.key}
                  href={item.href}
                  className={`nav-row ${item.key === active ? "is-active" : ""}`}
                  aria-current={item.key === active ? "page" : undefined}
                  onClick={(e) => go(e, item.href)}
                >
                  <Icon name={item.icon} size={13.5} />
                  <span className="nav-label">{item.label}</span>
                  {item.count ? <span className="nav-count">{item.count}</span> : null}
                </a>
              ))}
            </div>
          </div>
        );
      })}
    </nav>
  );
}

function OrgSwitcher({ org, section }: { org: Org; section: NavKey }) {
  const { orgs, billing } = useSession();
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        ref={trigger}
        type="button"
        className={`org-pill ${open ? "is-open" : ""}`}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
      >
        <Icon name="building" size={12.5} className="org-pill-icon" />
        <span className="org-pill-name">{org.name}</span>
        <Icon name="chevron-down" size={12} className="org-pill-chev" />
      </button>
      <Menu anchor={trigger} open={open} onClose={() => setOpen(false)} label="Organizations" width={240}>
        {orgs.map((o) => (
          <MenuOption
            key={o.id}
            icon="building"
            title={o.name}
            selected={o.id === org.id}
            onSelect={() => {
              setOpen(false);
              const keep = section === "billing" ? (billing ? "billing" : "members") : section === "audit" && canManage(o.my_role) ? "audit" : "members";
              navigate(orgPath(o.id, keep));
            }}
          />
        ))}
      </Menu>
    </>
  );
}

function AccountMenu() {
  const { account, signOut } = useSession();
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  if (!account) {
    return null;
  }
  const name = displayName(account);
  return (
    <>
      <button ref={trigger} type="button" className="avatar-btn" aria-label="Account" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        <Avatar name={name} src={account.avatar_url} size={28} />
      </button>
      <Menu anchor={trigger} open={open} onClose={() => setOpen(false)} label="Account" variant="account" align="end">
        <div className="am-head">
          <Avatar name={name} src={account.avatar_url} size={40} />
          <div className="am-who">
            <p className="am-name">{name}</p>
            {name !== account.email ? <p className="am-email">{account.email}</p> : null}
          </div>
        </div>
        <div className="am-group">
          <button
            className="am-item"
            type="button"
            role="menuitem"
            onClick={() => {
              setOpen(false);
              navigate("/account");
            }}
          >
            <Icon name="user" size={19} />
            Profile
          </button>
          <button
            className="am-item am-signout"
            type="button"
            role="menuitem"
            onClick={async () => {
              setOpen(false);
              await signOut();
              navigate("/signin", { replace: true });
            }}
          >
            <Icon name="logout" size={19} />
            Sign out
          </button>
        </div>
      </Menu>
    </>
  );
}

function MobileNav({ org, active }: { org: Org | null; active: NavKey }) {
  const groups = useNav(org);
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  return (
    <>
      <IconButton ref={trigger} icon="list" label="Menu" className="mobile-only" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)} />
      <Menu anchor={trigger} open={open} onClose={() => setOpen(false)} label="Menu" width={240} align="end">
        {groups.flatMap((g) =>
          g.items.map((item) => (
            <MenuOption
              key={item.key}
              icon={item.icon}
              title={item.label}
              selected={item.key === active}
              onSelect={() => {
                setOpen(false);
                navigate(item.href);
              }}
            />
          )),
        )}
      </Menu>
    </>
  );
}

let lastOrgId: string | null = null;

export function Shell({ orgId, active, children }: { orgId: string | null; active: NavKey; children: ReactNode }) {
  const { orgs } = useSession();
  const [theme, toggleTheme] = useTheme();
  if (orgId) {
    lastOrgId = orgId;
  }
  const org = orgs.find((o) => o.id === (orgId ?? lastOrgId)) ?? orgs[0] ?? null;

  return (
    <div className="app">
      <header className="topbar">
        <div className="topbar-left">
          <a className="brand" href={org ? orgPath(org.id) : "/account"} aria-label="Qubit" onClick={(e) => go(e, org ? orgPath(org.id) : "/account")}>
            <Lockup height={22} />
          </a>
          {org ? <OrgSwitcher org={org} section={active} /> : null}
        </div>
        <div className="topbar-right">
          <MobileNav org={org} active={active} />
          <IconButton icon={theme === "dark" ? "sun" : "moon"} label={theme === "dark" ? "Light mode" : "Dark mode"} onClick={toggleTheme} />
          <AccountMenu />
        </div>
      </header>
      <div className="bento">
        <Sidebar org={org} active={active} />
        <main className="content pane">
          {children}
        </main>
      </div>
    </div>
  );
}
