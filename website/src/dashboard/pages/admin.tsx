// The server, for its administrators: what it runs and how many use it, then its email provider
// (Amazon SES or SMTP), which sends sign-in links and invitations.
import { useState } from "react";
import { api, errorMessage } from "../api/client.ts";
import type { AdminOverview, EmailView } from "../api/types.ts";
import { Badge, Button } from "../components/controls.tsx";
import { Modal } from "../components/overlay.tsx";
import { Bone, Card, EmptyState, ErrorLine, PageHeader, RowsSkeleton, useResource } from "../components/page.tsx";
import { PROVIDER_NAMES, ProviderLogo, useEmailForm } from "./email-form.tsx";

export function AdminPage() {
  const overview = useResource(() => api<AdminOverview>("/admin/overview"), []);
  const [email, setEmail] = useState<EmailView | null>(null);
  const view = email ?? overview.data?.email ?? null;

  return (
    <>
      <PageHeader title="Server" />
      {overview.error ? (
        <Card>
          <ErrorLine>{errorMessage(overview.error)}</ErrorLine>
        </Card>
      ) : !overview.data || !view ? (
        <AdminSkeleton />
      ) : (
        <>
          <Overview o={overview.data} />
          <EmailSection view={view} onChange={setEmail} />
        </>
      )}
    </>
  );
}

function Overview({ o }: { o: AdminOverview }) {
  const stats: [string, React.ReactNode][] = [
    ["Version", <span className="stat-mono">{o.version}</span>],
    ["Users", o.users.toLocaleString("en-US")],
    ["Organizations", o.orgs.toLocaleString("en-US")],
    ["Sign-ups", o.signups_allowed ? <Badge tone="green">OPEN</Badge> : <Badge tone="grey">CLOSED</Badge>],
  ];
  const urls: [string, string | null][] = [
    ["Public URL", o.public_url],
    ["Dashboard URL", o.web_url && o.web_url !== o.public_url ? o.web_url : null],
  ];
  return (
    <Card className="settings server-overview">
      <div className="stats">
        {stats.map(([label, value]) => (
          <div key={label} className="stat">
            <span className="stat-label">{label}</span>
            <span className="stat-value">{value}</span>
          </div>
        ))}
      </div>
      {urls
        .filter(([, url]) => url)
        .map(([label, url]) => (
          <div key={label} className="setting">
            <span className="setting-name">{label}</span>
            <span className="setting-value">
              <span className="mono-pill url-pill">{url}</span>
            </span>
          </div>
        ))}
    </Card>
  );
}

function EmailSection({ view, onChange }: { view: EmailView; onChange: (v: EmailView) => void }) {
  const [editing, setEditing] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [busy, setBusy] = useState(false);
  const [test, setTest] = useState<"idle" | "sending" | "sent">("idle");
  const [error, setError] = useState<string | null>(null);
  const locked = view.password_required;
  const fromEnv = view.source === "env";

  const sendTest = async () => {
    setTest("sending");
    setError(null);
    try {
      await api("/admin/email/test", { method: "POST", body: {} });
      setTest("sent");
      window.setTimeout(() => setTest("idle"), 1600);
    } catch (e) {
      setTest("idle");
      setError(errorMessage(e));
    }
  };

  const remove = async () => {
    setBusy(true);
    try {
      onChange(await api<EmailView>("/admin/email", { method: "DELETE" }));
      setRemoving(false);
      setError(null);
    } catch (e) {
      setError(errorMessage(e));
      setRemoving(false);
    } finally {
      setBusy(false);
    }
  };

  const rows: [string, React.ReactNode, string?][] = [];
  if (view.configured) {
    rows.push([
      "Provider",
      <span className="provider-value">
        <ProviderLogo provider={view.provider} size={17} />
        <span>{PROVIDER_NAMES[view.provider ?? "smtp"]}</span>
        {view.provider === "ses" && view.ses ? <span className="mono-pill">{view.ses.region}</span> : null}
        {view.provider === "smtp" && view.smtp ? <span className="mono-pill">{`${view.smtp.host}:${view.smtp.port}`}</span> : null}
      </span>,
      fromEnv ? "Set by the server’s environment." : undefined,
    ]);
    if (view.provider === "ses" && view.ses) {
      rows.push(["Access key ID", <span className="mono-pill">{view.ses.access_key_id}</span>]);
    }
    if (view.provider === "smtp" && view.smtp) {
      rows.push(["Security", view.smtp.security === "tls" ? "TLS" : view.smtp.security === "starttls" ? "STARTTLS" : "None"]);
      if (view.smtp.username) {
        rows.push(["User name", <span className="mono-pill">{view.smtp.username}</span>]);
      }
    }
    rows.push(["From", view.from ?? "—"]);
  }

  return (
    <>
      <div className="section-head">
        <h2 className="section-head-title">Email</h2>
        {view.configured ? (
          <div className="page-actions">
            <Button tone={test === "sent" ? "create" : "secondary"} icon={test === "sent" ? "check" : "send"} busy={test === "sending"} onClick={() => void sendTest()}>
              {test === "sent" ? "Sent" : "Send test"}
            </Button>
            {view.editable ? (
              <>
                <Button tone="secondary" disabled={locked} onClick={() => setEditing(true)}>
                  Edit
                </Button>
                <Button tone="danger" disabled={locked} onClick={() => setRemoving(true)}>
                  Remove
                </Button>
              </>
            ) : null}
          </div>
        ) : null}
      </div>
      <Card className="settings">
        {view.configured ? (
          rows.map(([name, value, why]) => (
            <div key={name} className="setting">
              <div className="setting-label">
                <span className="setting-name">{name}</span>
                {why ? <span className="setting-why">{why}</span> : null}
              </div>
              <span className="setting-value">{value}</span>
            </div>
          ))
        ) : (
          <EmptyState
            icon="mail"
            title="No email provider"
            line={locked ? undefined : "Sign-in links and invitation emails need one."}
            action={
              <Button tone="create" icon="plus" disabled={locked} onClick={() => setEditing(true)}>
                Add
              </Button>
            }
          />
        )}
        {locked && view.editable ? <p className="card-note">Sign in with your master password to change email.</p> : null}
        {error ? <ErrorLine>{error}</ErrorLine> : null}
      </Card>
      {editing ? (
        <EmailModal
          view={view}
          onClose={() => setEditing(false)}
          onSaved={(v) => {
            onChange(v);
            setEditing(false);
            setError(null);
          }}
        />
      ) : null}
      <Modal
        open={removing}
        onClose={() => setRemoving(false)}
        title="Remove the email provider?"
        line="Sign-in links and invitation emails stop until you add one again."
        footer={
          <>
            <Button tone="secondary" block onClick={() => setRemoving(false)}>
              Cancel
            </Button>
            <Button tone="danger" block busy={busy} onClick={() => void remove()}>
              Remove
            </Button>
          </>
        }
      />
    </>
  );
}

function EmailModal({ view, onClose, onSaved }: { view: EmailView; onClose: () => void; onSaved: (v: EmailView) => void }) {
  const form = useEmailForm(view);
  const submit = async () => {
    const saved = await form.save();
    if (saved) {
      onSaved(saved);
    }
  };
  return (
    <Modal
      open
      onClose={onClose}
      title="Email provider"
      width={480}
      footer={
        <>
          <Button tone="secondary" block onClick={onClose}>
            Cancel
          </Button>
          <Button tone="primary" block busy={form.busy} disabled={form.invalid} onClick={() => void submit()}>
            Save
          </Button>
        </>
      }
    >
      <form
        className="modal-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        {form.fields}
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}

function AdminSkeleton() {
  return (
    <>
      <Card className="settings server-overview">
        <div className="stats" aria-busy="true" aria-label="Loading">
          {[0, 1, 2, 3].map((i) => (
            <div key={i} className="stat">
              <Bone w={56} h={10} />
              <Bone w={44 + (i % 2) * 18} h={18} />
            </div>
          ))}
        </div>
        <div className="setting">
          <Bone w={80} h={11} />
          <Bone w={180} h={18} />
        </div>
      </Card>
      <div className="section-head">
        <Bone w={60} h={14} />
      </div>
      <Card className="settings">
        <RowsSkeleton rows={3} avatar={0} twoLines={false} />
      </Card>
    </>
  );
}
