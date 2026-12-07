// Members and invitations, drawn like the app's SSH Members view (ssh/org.rs render_members).
import { useRef, useState } from "react";
import { api, errorMessage } from "../api/client.ts";
import { canManage, type Invite, type MemberWithKeys, type Org, type Role } from "../api/types.ts";
import { Avatar, Badge, Button, IconButton, ROLES, RoleBadge, YouBadge } from "../components/controls.tsx";
import { SearchField } from "../components/fields.tsx";
import { Icon } from "../components/icon.tsx";
import { Menu, MenuOption, MenuRow, MenuSeparator, Modal, Submenu, Tooltip, useToast } from "../components/overlay.tsx";
import { Card, EmptyState, ErrorLine, PageHeader, RowsSkeleton, SectionTitle, useResource } from "../components/page.tsx";
import { ago, displayName, left } from "../lib/format.ts";
import { useSession } from "../session.tsx";
import { InviteModal, inviteLink } from "./invite-modal.tsx";

const ROLE_ORDER: Role[] = ["owner", "admin", "member", "read_only"];

const ROLE_COLOR: Record<Role, string> = {
  owner: "var(--role-owner)",
  admin: "var(--role-admin)",
  member: "var(--role-member)",
  read_only: "var(--role-read)",
};

export function MembersPage({ org }: { org: Org }) {
  const { account, refresh, server } = useSession();
  const toast = useToast();
  const manage = canManage(org.my_role);
  const members = useResource(() => api<MemberWithKeys[]>(`/orgs/${org.id}/members`), [org.id]);
  const invites = useResource(manage ? () => api<Invite[]>(`/orgs/${org.id}/invites`) : null, [org.id, manage]);
  const [query, setQuery] = useState("");
  const [inviting, setInviting] = useState(false);
  const [removing, setRemoving] = useState<MemberWithKeys["member"] | null>(null);
  const [revoking, setRevoking] = useState<Invite | null>(null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState<string | null>(null);

  const q = query.trim().toLowerCase();
  const rows = (members.data ?? [])
    .map((m) => m.member)
    .filter((m) => !q || `${m.name} ${m.email}`.toLowerCase().includes(q))
    .sort(
      (a, b) =>
        Number(a.status === "confirmed") - Number(b.status === "confirmed") ||
        ROLE_ORDER.indexOf(a.role) - ROLE_ORDER.indexOf(b.role) ||
        displayName(a).localeCompare(displayName(b)),
    );
  const inviteRows = (invites.data ?? []).filter((i) => !q || i.email.toLowerCase().includes(q));

  const setRole = async (userId: string, role: Role) => {
    const before = members.data;
    members.set((list) => list?.map((m) => (m.member.user_id === userId ? { ...m, member: { ...m.member, role } } : m)) ?? null);
    try {
      await api(`/orgs/${org.id}/members/${userId}/role`, { method: "PUT", body: { role } });
    } catch (e) {
      members.set(() => before);
      toast({ kind: "error", message: errorMessage(e) });
    }
  };

  const remove = async () => {
    if (!removing) {
      return;
    }
    setBusy(true);
    try {
      await api(`/orgs/${org.id}/members/${removing.user_id}/remove`, { method: "POST", body: { rotations: [] } });
      members.set((list) => list?.filter((m) => m.member.user_id !== removing.user_id) ?? null);
      setRemoving(null);
      void refresh();
    } catch (e) {
      toast({ kind: "error", message: errorMessage(e) });
    } finally {
      setBusy(false);
    }
  };

  const revoke = async () => {
    if (!revoking) {
      return;
    }
    setBusy(true);
    try {
      await api(`/invites/${revoking.id}`, { method: "DELETE" });
      invites.set((list) => list?.filter((i) => i.id !== revoking.id) ?? null);
      setRevoking(null);
    } catch (e) {
      toast({ kind: "error", message: errorMessage(e) });
    } finally {
      setBusy(false);
    }
  };

  const copy = async (key: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(key);
      window.setTimeout(() => setCopied((c) => (c === key ? null : c)), 1600);
    } catch {
      toast({ kind: "error", message: "Couldn't copy. Select the link and copy it yourself." });
    }
  };

  const confirmedRemoval = removing?.status === "confirmed";

  return (
    <>
      <PageHeader title="Members">
        <SearchField label="Search members" value={query} onChange={setQuery} />
        {manage ? (
          <Button tone="create" icon="plus" onClick={() => setInviting(true)}>
            Invite
          </Button>
        ) : null}
      </PageHeader>

      <Card>
        {members.loading || (manage && invites.loading) ? (
          <RowsSkeleton rows={4} />
        ) : members.error ? (
          <ErrorLine>{errorMessage(members.error)}</ErrorLine>
        ) : rows.length === 0 ? (
          <EmptyState icon="users" title={q ? "No members match" : "No members"} />
        ) : (
          <div className="rows">
            {rows.map((m) => {
              const isMe = m.user_id === account?.user_id;
              const canEdit = manage && !isMe && !(m.role === "owner" && org.my_role !== "owner");
              return (
                <div key={m.user_id} className="row row-member">
                  <Avatar name={displayName(m)} src={m.avatar_url} size={30} />
                  <div className="row-main">
                    <div className="row-line">
                      <span className="row-name">{displayName(m)}</span>
                      <RoleBadge role={m.role} />
                      {isMe ? <YouBadge /> : null}
                      {m.status === "accepted" ? (
                        <Tooltip label="Confirm in the Qubit app, which shares the vault keys with them.">
                          <span tabIndex={0} className="tip-target">
                            <Badge tone="yellow">NEEDS CONFIRMING</Badge>
                          </span>
                        </Tooltip>
                      ) : null}
                    </div>
                    {m.name.trim() ? <span className="row-sub">{m.email}</span> : null}
                  </div>
                  <span className="row-meta wide-only">{ago(m.joined_at)}</span>
                  <div className="row-menu-slot">
                    {canEdit ? (
                      <MemberMenu
                        role={m.role}
                        allowOwner={org.my_role === "owner"}
                        onRole={(r) => void setRole(m.user_id, r)}
                        onRemove={() => setRemoving(m)}
                      />
                    ) : null}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        {manage && inviteRows.length > 0 ? (
          <>
            <SectionTitle>Invitations</SectionTitle>
            <div className="rows">
              {inviteRows.map((inv) => {
                const link = inviteLink(inv, server);
                const key = `inv-${inv.id}`;
                return (
                  <div key={inv.id} className="row row-invite">
                    <span className="invite-icon">
                      <Icon name="mail" size={14} />
                    </span>
                    <div className="row-main row-line">
                      <span className="row-name">{inv.email}</span>
                      <RoleBadge role={inv.role} />
                    </div>
                    <span className="row-meta">{left(inv.expires_at)}</span>
                    <Button tone={copied === key ? "create" : "secondary"} icon={copied === key ? "check" : "copy"} onClick={() => void copy(key, link)}>
                      {copied === key ? "Copied" : "Copy link"}
                    </Button>
                    <InviteMenu onRevoke={() => setRevoking(inv)} />
                  </div>
                );
              })}
            </div>
          </>
        ) : null}
      </Card>

      {inviting ? (
        <InviteModal
          org={org}
          onClose={() => setInviting(false)}
          onCreated={(inv) => invites.set((list) => [...(list ?? []), inv])}
        />
      ) : null}

      <Modal
        open={!!removing && !confirmedRemoval}
        onClose={() => setRemoving(null)}
        title={`Remove ${removing ? displayName(removing) : ""}?`}
        line="They lose access to this organization right away."
        footer={
          <>
            <Button tone="secondary" block onClick={() => setRemoving(null)}>
              Cancel
            </Button>
            <Button tone="danger" block busy={busy} onClick={() => void remove()}>
              Remove
            </Button>
          </>
        }
      />

      <Modal
        open={!!removing && confirmedRemoval}
        onClose={() => setRemoving(null)}
        title={`Remove ${removing ? displayName(removing) : ""} in the app`}
        line="Removing a confirmed member rotates every vault key, which only the Qubit app can do."
        footer={
          <Button tone="primary" block onClick={() => setRemoving(null)}>
            Close
          </Button>
        }
      />

      <Modal
        open={!!revoking}
        onClose={() => setRevoking(null)}
        title={`Revoke the invite to ${revoking?.email ?? ""}?`}
        line="The link stops working."
        footer={
          <>
            <Button tone="secondary" block onClick={() => setRevoking(null)}>
              Cancel
            </Button>
            <Button tone="danger" block busy={busy} onClick={() => void revoke()}>
              Revoke
            </Button>
          </>
        }
      />
    </>
  );
}

function MemberMenu({ role, allowOwner, onRole, onRemove }: { role: Role; allowOwner: boolean; onRole: (r: Role) => void; onRemove: () => void }) {
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const roles = ROLE_ORDER.filter((r) => allowOwner || r !== "owner");
  return (
    <>
      <IconButton ref={trigger} icon="dots" label="Member actions" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)} />
      <Menu anchor={trigger} open={open} onClose={() => setOpen(false)} label="Member actions" width={200} align="end">
        <Submenu icon="shield" label="Role">
          {roles.map((r) => (
            <MenuOption
              key={r}
              icon={ROLES[r].icon}
              iconColor={ROLE_COLOR[r]}
              title={ROLES[r].label}
              selected={r === role}
              onSelect={() => {
                setOpen(false);
                if (r !== role) {
                  onRole(r);
                }
              }}
            />
          ))}
        </Submenu>
        <MenuSeparator />
        <MenuRow
          icon="logout"
          label="Remove"
          danger
          onSelect={() => {
            setOpen(false);
            onRemove();
          }}
        />
      </Menu>
    </>
  );
}

function InviteMenu({ onRevoke }: { onRevoke: () => void }) {
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  return (
    <>
      <IconButton ref={trigger} icon="dots" label="Invite actions" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)} />
      <Menu anchor={trigger} open={open} onClose={() => setOpen(false)} label="Invite actions" width={180} align="end">
        <MenuRow
          icon="x"
          label="Revoke"
          danger
          onSelect={() => {
            setOpen(false);
            onRevoke();
          }}
        />
      </Menu>
    </>
  );
}
