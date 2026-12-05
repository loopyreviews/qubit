// The email provider form, shared by the setup wizard and the Server page's Edit modal:
// Amazon SES (region, access key, secret, from) or SMTP (host, port, security, login, from).
// The server connects and authenticates before it saves, so a 422 carries the SMTP error.
import { useState } from "react";
import { api, ApiError, errorMessage } from "../api/client.ts";
import type { EmailProvider, EmailSettings, EmailView, SmtpSecurity } from "../api/types.ts";
import { Picker, PasswordField, Segmented, TextField, type PickerOption } from "../components/fields.tsx";
import { AwsLogo, Icon } from "../components/icon.tsx";
import { ErrorLine } from "../components/page.tsx";
import { accessKeyIdError, fromError, hostError, portError, secretError } from "../lib/validation.ts";

export const SES_REGIONS: [string, string][] = [
  ["us-east-1", "N. Virginia"],
  ["us-east-2", "Ohio"],
  ["us-west-1", "N. California"],
  ["us-west-2", "Oregon"],
  ["ca-central-1", "Canada"],
  ["eu-west-1", "Ireland"],
  ["eu-west-2", "London"],
  ["eu-west-3", "Paris"],
  ["eu-central-1", "Frankfurt"],
  ["eu-north-1", "Stockholm"],
  ["eu-south-1", "Milan"],
  ["ap-south-1", "Mumbai"],
  ["ap-northeast-1", "Tokyo"],
  ["ap-northeast-2", "Seoul"],
  ["ap-northeast-3", "Osaka"],
  ["ap-southeast-1", "Singapore"],
  ["ap-southeast-2", "Sydney"],
  ["sa-east-1", "São Paulo"],
  ["me-south-1", "Bahrain"],
  ["af-south-1", "Cape Town"],
  ["il-central-1", "Tel Aviv"],
];

const REGION_OPTIONS: PickerOption<string>[] = SES_REGIONS.map(([code, city]) => ({ value: code, icon: "world", title: code, desc: city }));

const SECURITY_OPTIONS: PickerOption<SmtpSecurity>[] = [
  { value: "tls", icon: "lock", iconColor: "var(--green)", title: "TLS", desc: "Encrypted from the start, usually port 465" },
  { value: "starttls", icon: "shield-lock", iconColor: "var(--blue)", title: "STARTTLS", desc: "Upgrades to TLS, usually port 587" },
  { value: "none", icon: "alert-triangle", iconColor: "var(--orange)", title: "None", desc: "Unencrypted, only inside a private network" },
];

const DEFAULT_PORT: Record<SmtpSecurity, string> = { tls: "465", starttls: "587", none: "25" };

export const PROVIDER_NAMES: Record<EmailProvider, string> = { ses: "Amazon SES", smtp: "SMTP" };

/** The provider's mark: AWS in its colours for SES, the mail icon for SMTP. */
export function ProviderLogo({ provider, size = 18 }: { provider: EmailProvider | null; size?: number }) {
  return provider === "ses" ? <AwsLogo size={size} /> : <Icon name="mail" size={size * 0.85} className="provider-mail" />;
}

type Field = "region" | "access_key_id" | "secret" | "host" | "port" | "username" | "password" | "from";

const MESSAGES: Record<string, string> = {
  password_required: "Sign in with your master password to change this.",
  email_from_env: "The server’s environment sets email, so it can’t be changed here.",
};

export type EmailChoice = EmailProvider | "skip";

export interface EmailForm {
  /** "skip" only when the form offers it (the setup wizard). */
  choice: EmailChoice;
  invalid: boolean;
  busy: boolean;
  error: string | null;
  save: () => Promise<EmailView | null>;
  fields: React.ReactNode;
}

export function useEmailForm(current: EmailView | null, { allowSkip = false }: { allowSkip?: boolean } = {}): EmailForm {
  const fromSettings = current?.source === "settings" ? current : null;
  const [provider, setProvider] = useState<EmailChoice>(fromSettings?.provider ?? "ses");
  const [region, setRegion] = useState(fromSettings?.ses?.region ?? "us-east-1");
  const [accessKeyId, setAccessKeyId] = useState(fromSettings?.ses?.access_key_id ?? "");
  const [secret, setSecret] = useState("");
  const [host, setHost] = useState(fromSettings?.smtp?.host ?? "");
  const [security, setSecurity] = useState<SmtpSecurity>(fromSettings?.smtp?.security ?? "starttls");
  const [port, setPort] = useState(String(fromSettings?.smtp?.port ?? DEFAULT_PORT.starttls));
  const [username, setUsername] = useState(fromSettings?.smtp?.username ?? "");
  const [password, setPassword] = useState("");
  const [from, setFrom] = useState(fromSettings?.from ?? "");
  const [touched, setTouched] = useState<Partial<Record<Field, boolean>>>({});
  const [submitted, setSubmitted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // A stored secret can stay as it is when the provider doesn't change.
  const keepSecret = fromSettings?.provider === "ses";
  const keepPassword = fromSettings?.provider === "smtp";

  const errors: Partial<Record<Field, string | null>> =
    provider === "skip"
      ? {}
      : provider === "ses"
      ? {
          access_key_id: accessKeyIdError(accessKeyId),
          secret: secretError(secret, "secret access key", keepSecret),
          from: fromError(from),
        }
      : {
          host: hostError(host),
          port: portError(port),
          username: username.length > 256 || /\s/.test(username) ? "Use a user name without spaces." : password && !username.trim() ? "Enter the user name for this password." : null,
          password: secretError(password, "password", true),
          from: fromError(from),
        };
  const invalid = Object.values(errors).some(Boolean);
  const shown = (f: Field) => ((submitted || touched[f]) && errors[f]) || null;
  const blur = (f: Field) => () => setTouched((t) => ({ ...t, [f]: true }));
  const edit = (set: (v: string) => void) => (v: string) => {
    set(v);
    setError(null);
  };

  const save = async (): Promise<EmailView | null> => {
    setSubmitted(true);
    if (invalid || provider === "skip") {
      return null;
    }
    const body: EmailSettings =
      provider === "ses"
        ? { provider, region, access_key_id: accessKeyId.trim(), from: from.trim(), ...(secret ? { secret_access_key: secret } : {}) }
        : {
            provider,
            host: host.trim(),
            port: Number(port),
            security,
            from: from.trim(),
            ...(username.trim() ? { username: username.trim() } : {}),
            ...(password ? { password } : {}),
          };
    setBusy(true);
    setError(null);
    try {
      const view = await api<EmailView>("/admin/email", { method: "PUT", body });
      setSecret("");
      setPassword("");
      return view;
    } catch (e) {
      setError(e instanceof ApiError ? (MESSAGES[e.code] ?? e.message) : errorMessage(e));
      return null;
    } finally {
      setBusy(false);
    }
  };

  const fields = (
    <div className="email-form">
      <Segmented
        label="Provider"
        value={provider}
        onChange={(p) => {
          setProvider(p);
          setError(null);
        }}
        options={[
          { value: "ses" as EmailChoice, label: "Amazon SES", icon: <AwsLogo size={16} /> },
          { value: "smtp" as EmailChoice, label: "SMTP", icon: <Icon name="mail" size={13} /> },
          ...(allowSkip ? [{ value: "skip" as EmailChoice, label: "Skip" }] : []),
        ]}
      />
      {provider === "skip" ? (
        <p key="skip" className="email-skip">
          Add it later on the Server page. Until then, you send invitation links yourself.
        </p>
      ) : (
      <div key={provider} className="email-fields">
        {provider === "ses" ? (
          <>
            <div className="form-grid">
              <Picker label="Region" value={region} options={REGION_OPTIONS} onChange={setRegion} searchable />
              <TextField
                label="Access key ID"
                spellCheck={false}
                autoCapitalize="characters"
                autoComplete="off"
                placeholder="AKIA…"
                className="field-mono"
                value={accessKeyId}
                onChange={edit((v) => setAccessKeyId(v.trim()))}
                onBlur={blur("access_key_id")}
                error={shown("access_key_id")}
              />
            </div>
            <PasswordField
              label="Secret access key"
              autoComplete="off"
              spellCheck={false}
              placeholder={keepSecret ? "Unchanged" : undefined}
              className="field-mono"
              value={secret}
              onChange={edit(setSecret)}
              onBlur={blur("secret")}
              error={shown("secret")}
            />
          </>
        ) : (
          <>
            <div className="form-grid form-grid-host">
              <TextField
                label="Host"
                spellCheck={false}
                autoCapitalize="off"
                autoComplete="off"
                placeholder="smtp.example.com"
                value={host}
                onChange={edit(setHost)}
                onBlur={blur("host")}
                error={shown("host")}
              />
              <TextField label="Port" inputMode="numeric" value={port} onChange={edit((v) => setPort(v.replace(/\D/g, "").slice(0, 5)))} onBlur={blur("port")} error={shown("port")} />
            </div>
            <div className="form-grid">
              <TextField
                label="User name"
                spellCheck={false}
                autoCapitalize="off"
                autoComplete="off"
                value={username}
                onChange={edit(setUsername)}
                onBlur={blur("username")}
                error={shown("username")}
              />
              <PasswordField
                label="Password"
                autoComplete="off"
                placeholder={keepPassword ? "Unchanged" : undefined}
                value={password}
                onChange={edit(setPassword)}
                onBlur={blur("password")}
                error={shown("password")}
              />
            </div>
            <Picker
              label="Security"
              value={security}
              options={SECURITY_OPTIONS}
              onChange={(s) => {
                // Follow the usual port while it is still the previous mode's default.
                if (Object.values(DEFAULT_PORT).includes(port)) {
                  setPort(DEFAULT_PORT[s]);
                }
                setSecurity(s);
                setError(null);
              }}
            />
          </>
        )}
        <TextField
          label="From"
          inputMode="email"
          spellCheck={false}
          autoCapitalize="off"
          placeholder="Qubit <noreply@example.com>"
          value={from}
          onChange={edit(setFrom)}
          onBlur={blur("from")}
          error={shown("from")}
        />
      </div>
      )}
      {error ? <ErrorLine>{error}</ErrorLine> : null}
    </div>
  );

  return { choice: provider, invalid: submitted && invalid, busy, error, save, fields };
}
