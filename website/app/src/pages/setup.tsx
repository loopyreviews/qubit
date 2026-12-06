// First-run setup of a self-hosted server, as a modal like the Mac app's welcome tour
// (crates/qubit-app/src/onboarding.rs): copy and step dots on the left, an art tile on the right.
// Token -> admin account (keys made by the vault's own code, WebAssembly in a worker) -> recovery
// key -> email provider -> test email -> done. The server answers /setup/account with the session
// cookie, so the rest of the wizard is signed in.
import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { api, ApiError, errorMessage } from "../api/client.ts";
import type { EmailView } from "../api/types.ts";
import { createAccountInWorker, type CreatedAccount } from "../auth/account.ts";
import { Button, DownloadButton, Spinner } from "../components/controls.tsx";
import { CheckRow, PasswordField, TextField } from "../components/fields.tsx";
import { Icon, Lockup } from "../components/icon.tsx";
import { Bone, ErrorLine } from "../components/page.tsx";
import { confirmError, emailError, nameError, newPasswordError, setupTokenError } from "../lib/validation.ts";
import { navigate } from "../router.ts";
import { useSession } from "../session.tsx";
import { PROVIDER_NAMES, ProviderLogo, useEmailForm } from "./email-form.tsx";
import { SetupArt } from "./setup-art.tsx";

type Step = "token" | "account" | "keys" | "recovery" | "email" | "test" | "done";
const STEPS: Step[] = ["token", "account", "keys", "recovery", "email", "test", "done"];

/** `#token=qbsetup_…` from the server log's link, read once and then dropped from the URL. */
function hashToken(): string {
  const m = /(?:^#|&)token=([^&]+)/.exec(location.hash);
  return m ? decodeURIComponent(m[1]) : "";
}

export function SetupPage() {
  const session = useSession();
  const [needed] = useState(() => session.server?.setup_needed === true);
  useEffect(() => {
    document.title = "Set up · Qubit";
  }, []);
  return (
    <div className="setup">
      <FauxShell />
      <div className="setup-backdrop">{needed ? <Wizard /> : <AlreadySetUp />}</div>
    </div>
  );
}

/** The setup modal's shape while the server says whether it still needs setting up. */
export function SetupSkeleton() {
  return (
    <div className="setup">
      <FauxShell />
      <div className="setup-backdrop">
        <div className="setup-modal" aria-busy="true" aria-label="Loading">
          <div className="setup-copy">
            <div className="setup-top">
              <Bone w={92} h={8} />
            </div>
            <div className="setup-step">
              <div className="setup-head">
                <Bone w="62%" h={28} />
                <Bone w="84%" h={12} />
              </div>
              <div className="setup-form">
                <Bone w="100%" h={36} round />
                <Bone w="100%" h={36} round />
              </div>
              <div className="setup-buttons">
                <Bone w={120} h={40} round />
              </div>
            </div>
          </div>
          <span className="art bone" style={{ background: "var(--skeleton)" }} />
        </div>
      </div>
    </div>
  );
}

/** The dashboard's frame, empty, behind the dimmed overlay. */
function FauxShell() {
  return (
    <div className="app setup-behind" aria-hidden="true">
      <header className="topbar">
        <div className="topbar-left">
          <Lockup height={22} />
        </div>
      </header>
      <div className="bento">
        <nav className="sidebar pane" />
        <main className="content pane" />
      </div>
    </div>
  );
}

function Frame({ step, art, children }: { step: Step | null; art: React.ComponentProps<typeof SetupArt>; children: ReactNode }) {
  const at = step ? STEPS.indexOf(step) : -1;
  return (
    <div className="setup-modal" role="dialog" aria-modal="true" aria-labelledby="setup-title">
      <div className="setup-copy">
        <div className="setup-top">
          {step ? (
            <span className="dots" style={{ ["--dot" as string]: at }} aria-label={`Step ${at + 1} of ${STEPS.length}`} role="img">
              {STEPS.map((s, i) => (
                <span key={s} className="dot" style={i > at ? { transform: "translateX(12px)" } : undefined} />
              ))}
              <span className="dot-active" />
            </span>
          ) : null}
        </div>
        <div key={step ?? "x"} className="setup-step">
          {children}
        </div>
      </div>
      <SetupArt {...art} />
    </div>
  );
}

function Head({ title, line }: { title: ReactNode; line?: ReactNode }) {
  return (
    <div className="setup-head">
      <h1 id="setup-title" className="setup-title">
        {title}
      </h1>
      {line ? <p className="setup-line">{line}</p> : null}
    </div>
  );
}

function AlreadySetUp() {
  const { status } = useSession();
  const signedIn = status === "signed-in";
  return (
    <Frame step={null} art={{ kind: "done" }}>
      <Head title="Already set up" line="This server has its admin account." />
      <div className="setup-buttons">
        <Button tone="primary" size="pill" onClick={() => navigate(signedIn ? "/orgs" : "/signin", { replace: true })} data-autofocus>
          {signedIn ? "Open dashboard" : "Sign in"}
        </Button>
      </div>
    </Frame>
  );
}

function Wizard() {
  const session = useSession();
  const [step, setStep] = useState<Step>("token");
  const [token, setToken] = useState(hashToken);
  const [tokenState, setTokenState] = useState<"idle" | "checking" | "ok">("idle");
  const [tokenError, setTokenError] = useState<string | null>(null);
  const [done, setDone] = useState(false);

  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [touched, setTouched] = useState<Record<string, boolean>>({});
  const [submitted, setSubmitted] = useState(false);
  const [accountError, setAccountError] = useState<string | null>(null);

  const [created, setCreated] = useState<Omit<CreatedAccount, "register"> & { email: string } | null>(null);
  const [saved, setSaved] = useState(false);
  const [copied, setCopied] = useState(false);

  const [emailView, setEmailView] = useState<EmailView | null>(null);
  const [emailLoaded, setEmailLoaded] = useState(false);

  const [test, setTest] = useState<{ state: "idle" | "sending" | "sent" | "failed"; error?: string }>({ state: "idle" });

  const checked = useRef(false);

  const check = async (t: string) => {
    setTokenState("checking");
    setTokenError(null);
    try {
      await api("/setup/check", { method: "POST", body: { token: t.trim() } });
      setTokenState("ok");
      return true;
    } catch (e) {
      setTokenState("idle");
      if (e instanceof ApiError && e.code === "setup_done") {
        setDone(true);
      } else if (e instanceof ApiError && e.code === "setup_token_invalid") {
        setTokenError("This token is wrong or no longer valid.");
      } else {
        setTokenError(errorMessage(e));
      }
      return false;
    }
  };

  // A link from the server log carries the token: check it straight away.
  useEffect(() => {
    if (location.hash) {
      history.replaceState(null, "", location.pathname + location.search);
    }
    if (token && !checked.current) {
      checked.current = true;
      void check(token);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  if (done) {
    return <AlreadySetUp />;
  }

  // ------------------------------------------------------------------------------- Steps

  const show = (f: string) => submitted || touched[f];
  const errs = {
    name: nameError(name),
    email: emailError(email),
    password: newPasswordError(password),
    confirm: confirmError(password, confirm),
  };
  const accountInvalid = Object.values(errs).some(Boolean);

  const createAccount = async (e: FormEvent) => {
    e.preventDefault();
    setSubmitted(true);
    if (accountInvalid) {
      return;
    }
    setAccountError(null);
    setStep("keys");
    try {
      const acct = await createAccountInWorker(name.trim(), email.trim(), password);
      await api("/setup/account", { method: "POST", body: acct.register, headers: { "X-Qubit-Setup": token.trim() } });
      setCreated({ recovery_key: acct.recovery_key, fingerprint: acct.fingerprint, email: acct.register.email });
      setPassword("");
      setConfirm("");
      setStep("recovery");
    } catch (err) {
      if (err instanceof ApiError && err.code === "setup_done") {
        setDone(true);
      } else if (err instanceof ApiError && err.code === "setup_token_invalid") {
        setTokenState("idle");
        setTokenError("This token is no longer valid. Get a new one from the server.");
        setStep("token");
      } else {
        setAccountError(err instanceof ApiError ? errorMessage(err) : "Couldn’t create the keys in this browser. Try again.");
        setStep("account");
      }
    }
  };

  const toEmail = async () => {
    setStep("email");
    if (!emailLoaded) {
      try {
        setEmailView(await api<EmailView>("/admin/email"));
      } catch {
        setEmailView(null);
      }
      setEmailLoaded(true);
    }
  };

  const sendTest = async () => {
    setTest({ state: "sending" });
    try {
      await api("/admin/email/test", { method: "POST", body: {} });
      setTest({ state: "sent" });
    } catch (e) {
      setTest({ state: "failed", error: errorMessage(e) });
    }
  };

  const finish = async () => {
    await session.refresh();
    navigate("/orgs", { replace: true });
  };

  if (step === "token") {
    const err = tokenError ?? (submitted && setupTokenError(token)) ?? null;
    return (
      <Frame step={step} art={{ kind: "server" }}>
        <Head
          title={
            <span className="setup-lockup-title">
              Set up <Lockup height={27} />
            </span>
          }
          line="Create the admin account for this server."
        />
        <form
          className="setup-form"
          noValidate
          onSubmit={async (e) => {
            e.preventDefault();
            setSubmitted(true);
            if (setupTokenError(token)) {
              return;
            }
            if (tokenState === "ok" || (await check(token))) {
              setSubmitted(false);
              setStep("account");
            }
          }}
        >
          <TextField
            label="Setup token"
            icon="key"
            className="field-mono"
            spellCheck={false}
            autoCapitalize="off"
            autoComplete="off"
            placeholder="qbsetup_…"
            value={token}
            onChange={(v) => {
              setToken(v.trim());
              setTokenState("idle");
              setTokenError(null);
            }}
            error={err || null}
            trailing={tokenState === "ok" ? <span className="field-ok"><Icon name="check" size={13} /></span> : tokenState === "checking" ? <span className="field-ok is-busy"><Spinner size={13} /></span> : null}
          />
          {tokenState !== "ok" ? <CommandRow label="Print the link on the server" command="qubit-server setup-link" /> : null}
          <div className="setup-buttons">
            <Button type="submit" tone="primary" size="pill" busy={tokenState === "checking"} disabled={submitted && !!setupTokenError(token)}>
              Continue
            </Button>
          </div>
        </form>
      </Frame>
    );
  }

  if (step === "account" || step === "keys") {
    const creating = step === "keys";
    return (
      <Frame step={step} art={{ kind: creating ? "keys" : "account", name, email }}>
        {creating ? (
          <>
            <Head title="Creating keys" line="Your keys are made in this browser. The server never sees them." />
            <div className="setup-working">
              <Spinner size={18} />
              <span>Deriving and encrypting</span>
            </div>
          </>
        ) : (
          <>
            <Head title="Admin account" line="Signs in to this dashboard and the Mac app." />
            <form className="setup-form" noValidate onSubmit={createAccount}>
              <div className="form-grid">
                <TextField label="Name" icon="user" autoComplete="name" autoFocus value={name} onChange={setName} onBlur={() => setTouched((t) => ({ ...t, name: true }))} error={show("name") ? errs.name : null} />
                <TextField
                  label="Email"
                  icon="mail"
                  inputMode="email"
                  autoCapitalize="off"
                  spellCheck={false}
                  autoComplete="username"
                  value={email}
                  onChange={setEmail}
                  onBlur={() => setTouched((t) => ({ ...t, email: true }))}
                  error={show("email") ? errs.email : null}
                />
              </div>
              <PasswordField
                label="Master password"
                icon="lock"
                autoComplete="new-password"
                value={password}
                onChange={setPassword}
                onBlur={() => setTouched((t) => ({ ...t, password: true }))}
                error={(show("password") || (password && errs.password && touched.confirm)) ? errs.password : null}
              />
              <PasswordField
                label="Confirm"
                icon="lock"
                autoComplete="new-password"
                value={confirm}
                onChange={setConfirm}
                onBlur={() => setTouched((t) => ({ ...t, confirm: true }))}
                error={show("confirm") ? errs.confirm : null}
              />
              {accountError ? <ErrorLine>{accountError}</ErrorLine> : null}
              <div className="setup-buttons">
                <Button type="submit" tone="primary" size="pill" disabled={submitted && accountInvalid}>
                  Create account
                </Button>
                <Button tone="secondary" size="pill" onClick={() => setStep("token")}>
                  Back
                </Button>
              </div>
            </form>
          </>
        )}
      </Frame>
    );
  }

  if (step === "recovery" && created) {
    const download = () => {
      const text = [
        "Qubit recovery kit",
        "",
        `Account:       ${created.email}`,
        `Server:        ${session.server?.public_url || location.origin}`,
        `Recovery key:  ${created.recovery_key}`,
        `Fingerprint:   ${created.fingerprint}`,
        "",
        "The recovery key is the only way back in if you forget your master password.",
        "Store it offline. Qubit can't reset your password or read your vault.",
        "",
      ].join("\n");
      const url = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
      const a = document.createElement("a");
      a.href = url;
      a.download = "Qubit Recovery Kit.txt";
      a.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    };
    return (
      <Frame step={step} art={{ kind: "recovery", email: created.email, recoveryKey: created.recovery_key }}>
        <Head title="Recovery key" line="The only way back in if you forget your master password." />
        <div className="setup-form">
          <div className="kit">
            <span className="kit-email">{created.email}</span>
            <span className="kit-key">{created.recovery_key}</span>
          </div>
          <div className="setup-row-buttons">
            <Button
              tone={copied ? "create" : "secondary"}
              icon={copied ? "check" : "copy"}
              onClick={async () => {
                try {
                  await navigator.clipboard.writeText(created.recovery_key);
                  setCopied(true);
                  window.setTimeout(() => setCopied(false), 1600);
                } catch {
                  setCopied(false);
                }
              }}
            >
              {copied ? "Copied" : "Copy"}
            </Button>
            <Button tone="secondary" icon="download" onClick={download}>
              Download .txt
            </Button>
          </div>
          <CheckRow checked={saved} onChange={setSaved}>
            I saved it
          </CheckRow>
          <div className="setup-buttons">
            <Button tone="primary" size="pill" disabled={!saved} onClick={() => void toEmail()}>
              Continue
            </Button>
          </div>
        </div>
      </Frame>
    );
  }

  if (step === "email") {
    return (
      <EmailStep
        view={emailView}
        loaded={emailLoaded}
        onSaved={(v) => {
          setEmailView(v);
          setTest({ state: "idle" });
          setStep("test");
        }}
        onSkip={() => setStep("done")}
        onNext={() => setStep("test")}
      />
    );
  }

  if (step === "test") {
    const to = created?.email ?? "";
    return (
      <Frame step={step} art={{ kind: test.state === "sent" ? "sent" : "email", provider: emailView?.provider ?? undefined }}>
        {test.state === "sent" ? (
          <ResultHead icon="mail" title="Test email sent" line={`Check ${to} for it.`} />
        ) : (
          <Head title="Test email" line={`Send one to ${to}.`} />
        )}
        <div className="setup-form">
          {test.state === "failed" ? <ErrorLine>{test.error}</ErrorLine> : null}
          <div className="setup-buttons">
            {test.state === "sent" ? (
              <Button tone="primary" size="pill" onClick={() => setStep("done")} data-autofocus>
                Continue
              </Button>
            ) : (
              <Button tone="primary" size="pill" icon="send" busy={test.state === "sending"} onClick={() => void sendTest()}>
                {test.state === "failed" ? "Send again" : "Send test"}
              </Button>
            )}
            {test.state === "sent" ? null : (
              <Button tone="secondary" size="pill" onClick={() => setStep("email")}>
                Back
              </Button>
            )}
          </div>
        </div>
      </Frame>
    );
  }

  return (
    <Frame step="done" art={{ kind: "done" }}>
      <ResultHead icon="server" title="Server ready" line={`Install the Mac app and sign in as ${created?.email ?? "the admin"}.`} />
      <div className="setup-buttons setup-buttons-done">
        <DownloadButton />
        {/* Grey beside the black (white on dark) download button, so the two read as two. */}
        <Button tone="secondary" size="pill" onClick={() => void finish()}>
          Open dashboard
        </Button>
      </div>
    </Frame>
  );
}

function EmailStep({
  view,
  loaded,
  onSaved,
  onSkip,
  onNext,
}: {
  view: EmailView | null;
  loaded: boolean;
  onSaved: (v: EmailView) => void;
  onSkip: () => void;
  onNext: () => void;
}) {
  const form = useEmailForm(view, { allowSkip: true });
  const fromEnv = view?.source === "env";
  return (
    <Frame step="email" art={{ kind: "email", provider: fromEnv ? (view?.provider ?? "smtp") : form.choice }}>
      <Head title="Email" line="Sends sign-in links and invitations." />
      {!loaded ? (
        <div className="setup-form" aria-busy="true" aria-label="Loading">
          <Bone w="100%" h={36} round />
          <div className="form-grid">
            <Bone w="100%" h={36} round />
            <Bone w="100%" h={36} round />
          </div>
          <Bone w="100%" h={36} round />
          <div className="setup-buttons">
            <Bone w={96} h={40} round />
          </div>
        </div>
      ) : fromEnv && view ? (
        <div className="setup-form">
          <div className="provider-row">
            <ProviderLogo provider={view.provider} />
            <span className="provider-name">{PROVIDER_NAMES[view.provider ?? "smtp"]}</span>
            <span className="provider-from">{view.from}</span>
          </div>
          <p className="setup-note">Set by the server’s environment.</p>
          <div className="setup-buttons">
            <Button tone="primary" size="pill" onClick={onNext}>
              Continue
            </Button>
          </div>
        </div>
      ) : (
        <form
          className="setup-form"
          noValidate
          onSubmit={async (e) => {
            e.preventDefault();
            if (form.choice === "skip") {
              onSkip();
              return;
            }
            const saved = await form.save();
            if (saved) {
              onSaved(saved);
            }
          }}
        >
          {form.fields}
          <div className="setup-buttons">
            <Button type="submit" tone="primary" size="pill" busy={form.busy} disabled={form.choice !== "skip" && form.invalid}>
              {form.choice === "skip" ? "Continue" : "Save"}
            </Button>
          </div>
        </form>
      )}
    </Frame>
  );
}

function ResultHead({ icon, title, line }: { icon: "mail" | "server"; title: string; line: string }) {
  return (
    <div className="setup-head result-head">
      <span className="result-pic">
        <Icon name={icon} size={22} />
        <span className="result-check">
          <Icon name="check" size={11} />
        </span>
      </span>
      <div>
        <h1 id="setup-title" className="result-title setup-result-title">
          {title}
        </h1>
        <p className="result-line">{line}</p>
      </div>
    </div>
  );
}

export function CommandRow({ label, command }: { label: string; command: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="field">
      <span className="field-label">{label}</span>
      <div className="link-row command-row">
        <Icon name="terminal-2" size={13} className="field-icon" />
        <span className="link-text">{command}</span>
        <Button
          tone={copied ? "create" : "secondary"}
          icon={copied ? "check" : "copy"}
         
          onClick={async () => {
            try {
              await navigator.clipboard.writeText(command);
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
    </div>
  );
}
