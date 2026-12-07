// Zero-knowledge sign-in: prelogin for the salt, Argon2id + HKDF in a worker, then login with the
// derived auth_key. The master password never leaves this tab; the session token never reaches JS.
import { useEffect, useRef, useState, type FormEvent } from "react";
import { api, ApiError } from "../api/client.ts";
import type { PreloginResponse } from "../api/types.ts";
import { kdfAcceptable } from "../auth/derive.ts";
import { deriveInWorker } from "../auth/kdf.ts";
import { Button, DownloadButton } from "../components/controls.tsx";
import { PasswordField, TextField } from "../components/fields.tsx";
import { Icon, Lockup } from "../components/icon.tsx";
import { Bone, ErrorLine } from "../components/page.tsx";
import { emailError, passwordError, totpError } from "../lib/validation.ts";
import { useTheme } from "../lib/theme.ts";
import { IconButton } from "../components/controls.tsx";

const MESSAGES: Record<string, string> = {
  invalid_credentials: "Wrong email or master password.",
  totp_invalid: "That code is wrong or was already used.",
  rate_limited: "Too many attempts. Try again in a minute.",
  email_not_configured: "Email sign-in isn’t set up on this server. Use your master password.",
};

export function SignInPage({ onSignedIn, magicLink = false }: { onSignedIn: () => Promise<void>; magicLink?: boolean }) {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [step, setStep] = useState<"password" | "totp" | "magic" | "sent">("password");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [touched, setTouched] = useState<Record<string, boolean>>({});
  const [submitted, setSubmitted] = useState(false);
  const authKey = useRef<string | null>(null);
  const [theme, toggleTheme] = useTheme();

  useEffect(() => {
    document.title = "Sign in · Qubit";
  }, []);

  const show = (f: string) => submitted || touched[f];
  const emailErr = show("email") ? emailError(email) : null;
  const pwErr = show("password") ? passwordError(password) : null;
  const codeErr = show("code") ? totpError(code) : null;

  const login = async (key: string, totp?: string) => {
    await api("/auth/login", {
      method: "POST",
      body: { email: email.trim().toLowerCase(), auth_key: key, totp: totp ?? null, device: "Web" },
    });
  };

  const fail = (e: unknown) => {
    if (e instanceof ApiError && e.code === "totp_required") {
      setStep("totp");
      setSubmitted(false);
      setError(null);
      return;
    }
    setError(e instanceof ApiError ? (MESSAGES[e.code] ?? e.message) : "Something went wrong. Try again.");
  };

  const submitPassword = async (e: FormEvent) => {
    e.preventDefault();
    setSubmitted(true);
    if (emailError(email) || passwordError(password)) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const pre = await api<PreloginResponse>("/auth/prelogin", { method: "POST", body: { email: email.trim().toLowerCase() } });
      if (!kdfAcceptable(pre.kdf)) {
        throw new ApiError(0, "kdf", "This account uses key settings the web can't run. Sign in from the Qubit app.");
      }
      const key = await deriveInWorker(password, pre.kdf_salt, pre.kdf);
      authKey.current = key;
      await login(key);
      setPassword("");
      await onSignedIn();
    } catch (err) {
      fail(err);
    } finally {
      setBusy(false);
    }
  };

  const submitCode = async (e: FormEvent) => {
    e.preventDefault();
    setSubmitted(true);
    if (totpError(code) || !authKey.current) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await login(authKey.current, code.replace(/\s/g, ""));
      authKey.current = null;
      setPassword("");
      await onSignedIn();
    } catch (err) {
      fail(err);
    } finally {
      setBusy(false);
    }
  };

  const submitMagic = async (e: FormEvent) => {
    e.preventDefault();
    setSubmitted(true);
    if (emailError(email)) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await api("/auth/magic/start", { method: "POST", body: { email: email.trim().toLowerCase() } });
      setStep("sent");
    } catch (err) {
      fail(err);
    } finally {
      setBusy(false);
    }
  };

  const toMagic = () => {
    setStep("magic");
    setPassword("");
    setError(null);
    setSubmitted(false);
    setTouched({});
  };

  const back = () => {
    setStep("password");
    setCode("");
    setError(null);
    setSubmitted(false);
    authKey.current = null;
  };

  return (
    <div className="signin">
      <div className="signin-corner">
        <IconButton icon={theme === "dark" ? "sun" : "moon"} label={theme === "dark" ? "Light mode" : "Dark mode"} onClick={toggleTheme} />
      </div>
      <div className="signin-card">
        <div className="signin-brand">
          <Lockup height={30} />
        </div>
        {step === "password" ? (
          <form className="signin-form" onSubmit={submitPassword} noValidate>
            <h1 className="signin-title">Sign in</h1>
            <TextField
              label="Email"
              icon="mail"
              type="email"
              autoComplete="username"
              autoFocus
              value={email}
              onChange={setEmail}
              onBlur={() => setTouched((t) => ({ ...t, email: true }))}
              error={emailErr}
            />
            <PasswordField
              label="Master password"
              icon="lock"
              autoComplete="current-password"
              value={password}
              onChange={setPassword}
              onBlur={() => setTouched((t) => ({ ...t, password: true }))}
              error={pwErr}
            />
            {error ? <ErrorLine>{error}</ErrorLine> : null}
            <Button type="submit" tone="primary" size="pill" block busy={busy} disabled={submitted && !!(emailError(email) || passwordError(password))}>
              Sign in
            </Button>
            {magicLink ? (
              <Button tone="secondary" size="pill" icon="mail" block onClick={toMagic}>
                Email me a link
              </Button>
            ) : null}
            <p className="signin-note">Your master password never leaves this browser.</p>
          </form>
        ) : step === "magic" ? (
          <form className="signin-form" onSubmit={submitMagic} noValidate>
            <h1 className="signin-title">Email me a link</h1>
            <TextField
              label="Email"
              icon="mail"
              type="email"
              autoComplete="username"
              autoFocus
              value={email}
              onChange={setEmail}
              onBlur={() => setTouched((t) => ({ ...t, email: true }))}
              error={emailErr}
            />
            {error ? <ErrorLine>{error}</ErrorLine> : null}
            <div className="signin-buttons">
              <Button tone="secondary" size="pill" onClick={back} disabled={busy}>
                Back
              </Button>
              <Button type="submit" tone="primary" size="pill" icon="send" busy={busy} disabled={submitted && !!emailError(email)}>
                Send link
              </Button>
            </div>
          </form>
        ) : step === "sent" ? (
          <div className="signin-result">
            <span className="signin-result-pic">
              <Icon name="mail" size={22} />
              <span className="result-check">
                <Icon name="check" size={11} />
              </span>
            </span>
            <h1 className="signin-title">Check your email</h1>
            <p className="signin-result-line">Open the link we sent to {email.trim().toLowerCase()}.</p>
            <Button tone="secondary" size="pill" block onClick={back}>
              Back to sign in
            </Button>
          </div>
        ) : (
          <form className="signin-form" onSubmit={submitCode} noValidate>
            <h1 className="signin-title">Two-factor code</h1>
            <TextField
              label="Code"
              icon="shield-lock"
              inputMode="numeric"
              autoComplete="one-time-code"
              maxLength={7}
              autoFocus
              className="field-code"
              value={code}
              onChange={(v) => setCode(v.replace(/[^\d ]/g, ""))}
              onBlur={() => setTouched((t) => ({ ...t, code: true }))}
              error={codeErr}
            />
            {error ? <ErrorLine>{error}</ErrorLine> : null}
            <div className="signin-buttons">
              <Button tone="secondary" size="pill" onClick={back} disabled={busy}>
                Back
              </Button>
              <Button type="submit" tone="primary" size="pill" busy={busy} disabled={submitted && !!totpError(code)}>
                Verify
              </Button>
            </div>
          </form>
        )}
        <div className="signin-download">
          <DownloadButton block />
        </div>
      </div>
    </div>
  );
}

/** The sign-in card's shape while the session loads (a signed-in visitor is sent on instead). */
export function SignInSkeleton() {
  const [theme, toggleTheme] = useTheme();
  return (
    <div className="signin">
      <div className="signin-corner">
        <IconButton icon={theme === "dark" ? "sun" : "moon"} label={theme === "dark" ? "Light mode" : "Dark mode"} onClick={toggleTheme} />
      </div>
      <div className="signin-card" aria-busy="true" aria-label="Loading">
        <div className="signin-brand">
          <Lockup height={30} />
        </div>
        <div className="signin-form signin-skeleton">
          <Bone w={96} h={20} />
          {[64, 118].map((w) => (
            <div key={w} className="field">
              <span className="field-label">
                <Bone w={w} h={9} />
              </span>
              <Bone w="100%" h={36} round />
            </div>
          ))}
          <Bone w="100%" h={40} round />
          <Bone w="72%" h={10} />
        </div>
        <div className="signin-download">
          <Bone w="100%" h={40} round />
        </div>
      </div>
    </div>
  );
}
