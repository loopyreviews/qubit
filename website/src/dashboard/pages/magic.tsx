// /signin/magic#token=qbm_…: the link from the "Sign in to Qubit" email. The token is read once
// and dropped from the URL; the server answers with the session cookie (a web session: it manages
// but can't touch keys). Accounts with two-factor are asked for a code with the same token.
import { useEffect, useRef, useState, type FormEvent } from "react";
import { api, ApiError, errorMessage } from "../api/client.ts";
import { Button, IconButton, Spinner } from "../components/controls.tsx";
import { TextField } from "../components/fields.tsx";
import { Icon, Lockup } from "../components/icon.tsx";
import { ErrorLine } from "../components/page.tsx";
import { useTheme } from "../lib/theme.ts";
import { totpError } from "../lib/validation.ts";
import { navigate } from "../router.ts";

function hashToken(): string {
  const m = /(?:^#|&)token=([^&]+)/.exec(location.hash);
  return m ? decodeURIComponent(m[1]) : "";
}

const MESSAGES: Record<string, string> = {
  totp_invalid: "That code is wrong or was already used.",
  rate_limited: "Too many attempts. Try again in a minute.",
};

export function MagicPage({ onSignedIn }: { onSignedIn: () => Promise<void> }) {
  const [token] = useState(hashToken);
  const [state, setState] = useState<"working" | "totp" | "failed">(token ? "working" : "failed");
  const [failure, setFailure] = useState<string | null>(token ? null : "This link is incomplete. Copy the whole link from the email, or ask for a new one.");
  const [code, setCode] = useState("");
  const [touched, setTouched] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const started = useRef(false);
  const [theme, toggleTheme] = useTheme();

  const finish = async (totp?: string) => {
    await api("/auth/magic/finish", { method: "POST", body: { token, ...(totp ? { totp } : {}) } });
    await onSignedIn();
    navigate("/orgs", { replace: true });
  };

  useEffect(() => {
    document.title = "Sign in · Qubit";
    if (location.hash) {
      history.replaceState(null, "", location.pathname + location.search);
    }
    if (!token || started.current) {
      return;
    }
    started.current = true;
    finish().catch((e) => {
      if (e instanceof ApiError && e.code === "totp_required") {
        setState("totp");
      } else {
        setState("failed");
        setFailure(e instanceof ApiError && e.code === "magic_link_invalid" ? "This link expired or was already used. Ask for a new one." : errorMessage(e));
      }
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const submitCode = async (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (totpError(code)) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await finish(code.replace(/\s/g, ""));
    } catch (err) {
      if (err instanceof ApiError && err.code === "magic_link_invalid") {
        setState("failed");
        setFailure("This link expired or was already used. Ask for a new one.");
      } else {
        setError(err instanceof ApiError ? (MESSAGES[err.code] ?? err.message) : "Something went wrong. Try again.");
      }
    } finally {
      setBusy(false);
    }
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
        {state === "working" ? (
          <div className="signin-working" role="status">
            <Spinner size={18} />
            <span>Signing in</span>
          </div>
        ) : state === "totp" ? (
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
              onBlur={() => setTouched(true)}
              error={touched ? totpError(code) : null}
            />
            {error ? <ErrorLine>{error}</ErrorLine> : null}
            <Button type="submit" tone="primary" size="pill" block busy={busy} disabled={touched && !!totpError(code)}>
              Verify
            </Button>
          </form>
        ) : (
          <div className="signin-result">
            <span className="signin-result-pic is-error">
              <Icon name="alert-triangle" size={22} />
            </span>
            <h1 className="signin-title">Link not valid</h1>
            <p className="signin-result-line">{failure}</p>
            <Button tone="primary" size="pill" block onClick={() => navigate("/signin", { replace: true })} data-autofocus>
              Back to sign in
            </Button>
          </div>
        )}
      </div>
    </div>
  );
}
