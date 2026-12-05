// Invite form, then a result screen (ssh/org.rs sheet_invite / sheet_invite_created).
import { useState, type FormEvent } from "react";
import { api, ApiError, errorMessage } from "../api/client.ts";
import type { Invite, InviteResponse, Org, Role, ServerInfo } from "../api/types.ts";
import { Avatar, Button } from "../components/controls.tsx";
import { Picker, TextField, type PickerOption } from "../components/fields.tsx";
import { Icon } from "../components/icon.tsx";
import { Modal } from "../components/overlay.tsx";
import { ErrorLine } from "../components/page.tsx";
import { emailError } from "../lib/validation.ts";
import { navigate, orgPath } from "../router.ts";
import { useSession } from "../session.tsx";

const DEFAULT_PUBLIC_URL = "https://cloud.usequbit.app";

export function inviteLink(inv: Invite, server: ServerInfo | null) {
  const base = (server?.public_url || DEFAULT_PUBLIC_URL).replace(/\/+$/, "");
  return `${base}/invite/${inv.token}`;
}

const OPTIONS: PickerOption<Role>[] = [
  { value: "admin", icon: "shield", iconColor: "var(--role-admin)", title: "Admin", desc: "Manages members, vaults and policies" },
  { value: "member", icon: "user", iconColor: "var(--role-member)", title: "Member", desc: "Uses shared hosts and keys" },
  { value: "read_only", icon: "eye", iconColor: "var(--role-read)", title: "Read only", desc: "Connects, can't change anything" },
];

const OWNER: PickerOption<Role> = { value: "owner", icon: "crown", iconColor: "var(--role-owner)", title: "Owner", desc: "Everything, including billing and owners" };

export function InviteModal({ org, onClose, onCreated }: { org: Org; onClose: () => void; onCreated: (inv: Invite) => void }) {
  const { server, billing } = useSession();
  const [email, setEmail] = useState("");
  const [role, setRole] = useState<Role>("member");
  const [touched, setTouched] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [needsPlan, setNeedsPlan] = useState(false);
  const [result, setResult] = useState<InviteResponse | null>(null);
  const [copied, setCopied] = useState(false);

  const invalid = emailError(email);
  const shownError = touched && email ? invalid : null;

  const submit = async (e?: FormEvent) => {
    e?.preventDefault();
    setTouched(true);
    if (invalid) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const res = await api<InviteResponse>(`/orgs/${org.id}/invites`, { method: "POST", body: { email: email.trim(), role } });
      onCreated(res.invite);
      setResult(res);
    } catch (err) {
      if (err instanceof ApiError && err.status === 402 && err.code === "plan_required" && billing) {
        setNeedsPlan(true);
        setError("Inviting more members needs Business.");
      } else {
        setError(errorMessage(err));
      }
    } finally {
      setBusy(false);
    }
  };

  const again = () => {
    setResult(null);
    setEmail("");
    setTouched(false);
    setCopied(false);
  };

  if (result) {
    const link = result.link ?? inviteLink(result.invite, server);
    const to = result.invite.email;
    let line = `Send ${to} the link below.`;
    if (result.emailed) {
      line = `We emailed ${to} this link.`;
    } else if (server?.smtp_enabled) {
      line = `The email to ${to} didn’t send, so send them the link below yourself.`;
    }
    return (
      <Modal open onClose={onClose} srTitle="Invite created" width={460}>
        <div className="result">
          <div className="result-head">
            <Avatar name={to} size={48}>
              <span className="result-check">
                <Icon name="check" size={11} />
              </span>
            </Avatar>
            <div>
              <h2 className="result-title">Invite created</h2>
              <p className="result-line">{line}</p>
            </div>
          </div>
          <div className="link-row">
            <span className="link-text">{link}</span>
            <Button
              tone={copied ? "create" : "secondary"}
              icon={copied ? "check" : "copy"}
              onClick={async () => {
                try {
                  await navigator.clipboard.writeText(link);
                  setCopied(true);
                  window.setTimeout(() => setCopied(false), 1600);
                } catch {
                  setCopied(false);
                }
              }}
            >
              {copied ? "Copied" : "Copy"}
            </Button>
          </div>
          <div className="modal-foot">
            <Button tone="secondary" icon="user-plus" block onClick={again}>
              Invite another
            </Button>
            <Button tone="primary" block onClick={onClose} data-autofocus>
              Done
            </Button>
          </div>
        </div>
      </Modal>
    );
  }

  return (
    <Modal
      open
      onClose={onClose}
      title={`Invite to ${org.name}`}
      width={420}
      footer={
        <>
          <Button tone="secondary" block onClick={onClose}>
            Cancel
          </Button>
          {needsPlan ? (
            <Button tone="primary" block onClick={() => navigate(orgPath(org.id, "billing"))}>
              Upgrade
            </Button>
          ) : (
            <Button tone="create" block busy={busy} disabled={!!invalid} onClick={() => void submit()}>
              Invite
            </Button>
          )}
        </>
      }
    >
      <form className="modal-form" onSubmit={submit} noValidate>
        <TextField
          label="Email"
          icon="mail"
          type="email"
          placeholder="name@company.com"
          value={email}
          onChange={(v) => {
            setEmail(v);
            setNeedsPlan(false);
            setError(null);
          }}
          onBlur={() => setTouched(true)}
          error={shownError}
        />
        <Picker label="Role" value={role} options={org.my_role === "owner" ? [OWNER, ...OPTIONS] : OPTIONS} onChange={setRole} />
        {error ? <ErrorLine>{error}</ErrorLine> : null}
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}
