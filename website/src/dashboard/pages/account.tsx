// The person only: their picture, name and email, their key fingerprint and two-factor, and
// signing out (here or everywhere). Laid out as one identity block, then sections of rows.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { api, ApiError } from "../api/client.ts";
import type { Account } from "../api/types.ts";
import { keyFingerprint } from "../auth/fingerprint.ts";
import { AvatarCrop, readPicture, type CroppedPicture } from "../components/avatar-crop.tsx";
import { Avatar, Badge, Button } from "../components/controls.tsx";
import { TextField } from "../components/fields.tsx";
import { Icon } from "../components/icon.tsx";
import { Menu, MenuRow, Modal, useToast } from "../components/overlay.tsx";
import { Bone, Card, PageHeader, SectionTitle } from "../components/page.tsx";
import { displayName } from "../lib/format.ts";
import { navigate } from "../router.ts";
import { useSession } from "../session.tsx";

export function AccountPage() {
  const { account, signOut, refresh } = useSession();
  const toast = useToast();
  // undefined while it is worked out; null when there are no keys or it failed.
  const [fingerprint, setFingerprint] = useState<string | null | undefined>(undefined);
  const [leaving, setLeaving] = useState(false);
  const [everywhere, setEverywhere] = useState(false);

  useEffect(() => {
    if (account?.public_keys) {
      keyFingerprint(account.public_keys).then(setFingerprint, () => setFingerprint(null));
    }
  }, [account]);

  // The link from "Confirm your new email" lands here as /account?confirm_email=<token>.
  const confirming = useRef(false);
  useEffect(() => {
    const token = new URLSearchParams(location.search).get("confirm_email");
    if (!token || confirming.current) {
      return;
    }
    confirming.current = true;
    navigate("/account", { replace: true });
    api<{ email: string }>("/account/email/confirm", { method: "POST", body: { token } }).then(
      async (r) => {
        await refresh();
        toast({ kind: "ok", message: `Your email is now ${r.email}` });
      },
      (e) => toast({ kind: "error", message: e instanceof ApiError ? sentence(e.message) : "Couldn't confirm the new email." }),
    );
  }, [refresh, toast]);

  if (!account) {
    return null;
  }
  const name = displayName(account);
  return (
    <>
      <PageHeader title="Profile" />
      <div className="profile-hero">
        <ProfilePicture account={account} />
        <div className="profile-who">
          <h2>{name}</h2>
          <p>{account.email}</p>
        </div>
      </div>

      <SectionTitle>Personal details</SectionTitle>
      <Card className="settings">
        <NameRow account={account} />
        <EmailRow account={account} />
        <div className="setting">
          <div className="setting-label">
            <span className="setting-name">Password</span>
            <span className="setting-why">Change it in the Qubit app. It never leaves your devices.</span>
          </div>
        </div>
      </Card>

      <SectionTitle>Security</SectionTitle>
      <Card className="settings">
        {fingerprint || (fingerprint === undefined && account.public_keys) ? (
          <div className="setting">
            <div className="setting-label">
              <span className="setting-name">Key fingerprint</span>
              <span className="setting-why">Admins compare it before sharing vault keys with you.</span>
            </div>
            <span className="setting-value">{fingerprint ? <span className="mono-pill">{fingerprint}</span> : <Bone w={168} h={20} />}</span>
          </div>
        ) : null}
        <div className="setting">
          <div className="setting-label">
            <span className="setting-name">Two-factor</span>
            {account.totp_enabled ? null : <span className="setting-why">Turn it on in the Qubit app.</span>}
          </div>
          <span className="setting-value">{account.totp_enabled ? <Badge tone="green">ON</Badge> : <Badge tone="grey">OFF</Badge>}</span>
        </div>
      </Card>

      <SectionTitle>Manage account</SectionTitle>
      <Card className="settings">
        <div className="setting">
          <span className="setting-name">Sign out</span>
          <span className="setting-value">
            <Button
              tone="secondary"
              icon="logout"
              busy={leaving}
              onClick={async () => {
                setLeaving(true);
                await signOut();
                navigate("/signin", { replace: true });
              }}
            >
              Sign out
            </Button>
          </span>
        </div>
        <div className="setting">
          <div className="setting-label">
            <span className="setting-name">Sign out everywhere</span>
            <span className="setting-why">Every device and browser, this one too.</span>
          </div>
          <span className="setting-value">
            <Button tone="danger" icon="logout" onClick={() => setEverywhere(true)}>
              Sign out everywhere
            </Button>
          </span>
        </div>
      </Card>
      {everywhere ? <SignOutEverywhere onClose={() => setEverywhere(false)} /> : null}
    </>
  );
}

// ------------------------------------------------------------------------------------ Picture

function ProfilePicture({ account }: { account: Account }) {
  const { refresh } = useSession();
  const toast = useToast();
  const input = useRef<HTMLInputElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const [menu, setMenu] = useState(false);
  const [chosen, setChosen] = useState<string | null>(null);

  const choose = () => {
    setMenu(false);
    input.current?.click();
  };

  const save = async (pic: CroppedPicture) => {
    try {
      await api("/account/avatar", { method: "PUT", body: { content_type: pic.contentType, data: pic.data } });
      await refresh();
      setChosen(null);
      return null;
    } catch (e) {
      return e instanceof ApiError ? sentence(e.message) : "Couldn't save the picture.";
    }
  };

  const remove = async () => {
    setMenu(false);
    try {
      await api("/account/avatar", { method: "DELETE" });
      await refresh();
    } catch (e) {
      toast({ kind: "error", message: e instanceof ApiError ? sentence(e.message) : "Couldn't remove the picture." });
    }
  };

  return (
    <>
      <button
        ref={button}
        type="button"
        className="profile-pic"
        aria-label={account.avatar_url ? "Change picture" : "Add a picture"}
        aria-haspopup={account.avatar_url ? "menu" : undefined}
        aria-expanded={account.avatar_url ? menu : undefined}
        onClick={() => (account.avatar_url ? setMenu((o) => !o) : choose())}
      >
        <Avatar name={displayName(account)} src={account.avatar_url} size={88} />
        <span className="profile-pic-cover" aria-hidden="true">
          <Icon name="camera" size={22} />
        </span>
      </button>
      <Menu anchor={button} open={menu} onClose={() => setMenu(false)} label="Picture" width={200}>
        <MenuRow icon="upload" label="Upload new" onSelect={choose} />
        <MenuRow icon="trash" label="Remove" danger onSelect={remove} />
      </Menu>
      <input
        ref={input}
        type="file"
        accept="image/png,image/jpeg,image/webp,image/gif"
        hidden
        onChange={async (e) => {
          const file = e.target.files?.[0];
          e.target.value = "";
          if (!file) {
            return;
          }
          try {
            setChosen(await readPicture(file));
          } catch (err) {
            toast({ kind: "error", message: (err as Error).message });
          }
        }}
      />
      {chosen ? <AvatarCrop src={chosen} onCancel={() => setChosen(null)} onSave={save} /> : null}
    </>
  );
}

// ------------------------------------------------------------------------------------ Details

/** A row whose value turns into a field on Edit: Enter or Save keeps it, Escape or Cancel drops it. */
function EditRow({
  label,
  value,
  inputType = "text",
  validate,
  onSave,
  done,
}: {
  label: string;
  value: string;
  inputType?: string;
  validate: (v: string) => string | null;
  /** Saves the value; returns the error to show under the field, or null. */
  onSave: (v: string) => Promise<string | null>;
  /** What to show in place of the value after a save that needs a next step. */
  done?: ReactNode;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(value);
  const [touched, setTouched] = useState(false);
  const [serverError, setServerError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const problem = validate(draft);
  const unchanged = draft.trim() === value;

  const start = () => {
    setDraft(value);
    setTouched(false);
    setServerError(null);
    setEditing(true);
  };
  const submit = async () => {
    setTouched(true);
    if (problem || unchanged) {
      if (unchanged) {
        setEditing(false);
      }
      return;
    }
    setSaving(true);
    const err = await onSave(draft.trim());
    setSaving(false);
    if (err) {
      setServerError(err);
    } else {
      setEditing(false);
    }
  };

  return (
    <div className={`setting setting-edit ${editing ? "is-editing" : ""}`}>
      <div className="setting-label">
        <span className="setting-name">{label}</span>
        {editing ? null : <span className="setting-why setting-current">{done ?? value}</span>}
      </div>
      {editing ? (
        <form
          className="setting-form"
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          <TextField
            label={label}
            hideLabel
            type={inputType}
            value={draft}
            autoFocus
            onChange={(v) => {
              setDraft(v);
              setServerError(null);
            }}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.stopPropagation();
                setEditing(false);
              }
            }}
            error={serverError ?? (touched || draft !== value ? problem : null)}
          />
          <div className="setting-form-actions">
            <Button onClick={() => setEditing(false)}>Cancel</Button>
            <Button tone="primary" type="submit" busy={saving} disabled={!!problem || unchanged}>
              Save
            </Button>
          </div>
        </form>
      ) : (
        <span className="setting-value">
          <Button onClick={start}>Edit</Button>
        </span>
      )}
    </div>
  );
}

// The server's rules (clean_name in crates/qubit-server/src/api/mod.rs).
function validateName(v: string) {
  const t = v.trim();
  if (!t) {
    return "Enter your name.";
  }
  if ([...t].length > 100) {
    return "Use 100 characters or fewer.";
  }
  if (/[\u0000-\u001f\u007f]/.test(t)) {
    return "Use letters, numbers and punctuation only.";
  }
  return null;
}

// valid_email in crates/qubit-server/src/api/mod.rs.
function validateEmail(v: string) {
  const t = v.trim();
  if (!t) {
    return "Enter an email address.";
  }
  const at = t.indexOf("@");
  const domain = at > 0 ? t.slice(at + 1) : "";
  if (t.length > 254 || at < 1 || !domain.includes(".") || domain.startsWith(".") || /\s/.test(t)) {
    return "Enter a valid email address, like you@example.com.";
  }
  return null;
}

function NameRow({ account }: { account: Account }) {
  const { refresh } = useSession();
  return (
    <EditRow
      label="Name"
      value={account.name}
      validate={validateName}
      onSave={async (name) => {
        try {
          await api("/account/name", { method: "PUT", body: { name } });
          await refresh();
          return null;
        } catch (e) {
          return e instanceof ApiError ? sentence(e.message) : "Couldn't save your name.";
        }
      }}
    />
  );
}

function EmailRow({ account }: { account: Account }) {
  const [sentTo, setSentTo] = useState<string | null>(null);
  return (
    <EditRow
      label="Email address"
      value={account.email}
      inputType="email"
      validate={validateEmail}
      done={
        sentTo ? (
          <>
            {account.email} · <span className="setting-pending">Check {sentTo} for a link to confirm it.</span>
          </>
        ) : undefined
      }
      onSave={async (email) => {
        try {
          await api("/account/email", { method: "POST", body: { email } });
          setSentTo(email.toLowerCase());
          return null;
        } catch (e) {
          if (e instanceof ApiError && e.code === "password_required") {
            return "Sign in with your master password to change your email.";
          }
          if (e instanceof ApiError && e.code === "email_taken") {
            return "Another account already uses that email.";
          }
          return e instanceof ApiError ? sentence(e.message) : "Couldn't send the confirmation email.";
        }
      }}
    />
  );
}

// ------------------------------------------------------------------------------------ Sign out

function SignOutEverywhere({ onClose }: { onClose: () => void }) {
  const { signOut } = useSession();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <Modal
      open
      onClose={onClose}
      title="Sign out everywhere?"
      line="Every device and browser signed in to your account signs out, this one too."
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button
            tone="danger"
            busy={busy}
            onClick={async () => {
              setBusy(true);
              try {
                await api("/account/sessions/revoke-all", { method: "POST" });
                await signOut();
                navigate("/signin", { replace: true });
              } catch (e) {
                setBusy(false);
                setError(e instanceof ApiError ? sentence(e.message) : "Couldn't sign out everywhere.");
              }
            }}
          >
            Sign out everywhere
          </Button>
        </>
      }
    >
      {error ? <p className="field-error modal-error">{error}</p> : null}
    </Modal>
  );
}

function sentence(s: string) {
  const t = s.trim();
  return t ? t[0].toUpperCase() + t.slice(1) + (/[.!?]$/.test(t) ? "" : ".") : t;
}
