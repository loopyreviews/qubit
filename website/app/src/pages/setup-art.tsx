// The setup wizard's art tiles: a flat render of what each step sets up (the server, the admin's
// account card, the keys, the recovery kit, the mail provider, the sent test, the finished
// server) on one of the welcome tour's palettes (scripts/onboarding-art.py), flattened: solid
// corner blobs over a solid base, no gradients, no shadows.
import type { EmailProvider } from "../api/types.ts";
import { Avatar, Badge } from "../components/controls.tsx";
import { Icon } from "../components/icon.tsx";
import { displayName } from "../lib/format.ts";
import { PROVIDER_NAMES, ProviderLogo } from "./email-form.tsx";

export type ArtKind = "server" | "account" | "keys" | "recovery" | "email" | "sent" | "done";

// The tour's colour families: sunset (overview), ocean (members), citrus (palette), orchid
// (hosts), mint (inspector). Values live in setup.css per theme.
const PALETTE: Record<ArtKind, string> = {
  server: "sunset",
  account: "ocean",
  keys: "citrus",
  recovery: "citrus",
  email: "orchid",
  sent: "orchid",
  done: "mint",
};

export interface ArtProps {
  kind: ArtKind;
  name?: string;
  email?: string;
  recoveryKey?: string | null;
  provider?: EmailProvider | "skip";
}

export function SetupArt(props: ArtProps) {
  return (
    <div className="art" data-palette={PALETTE[props.kind]} aria-hidden="true">
      <svg className="art-blobs" viewBox="0 0 432 548" preserveAspectRatio="xMidYMid slice">
        <rect width="432" height="548" className="art-b0" />
        <circle cx="30" cy="24" r="190" className="art-b1" />
        <circle cx="430" cy="10" r="160" className="art-b2" />
        <circle cx="16" cy="560" r="200" className="art-b3" />
        <circle cx="440" cy="548" r="180" className="art-b4" />
      </svg>
      <div key={props.kind} className="art-object">
        <ArtObject {...props} />
      </div>
    </div>
  );
}

function ArtObject({ kind, name, email, recoveryKey, provider }: ArtProps) {
  switch (kind) {
    case "server":
      return (
        <div className="art-stack">
          <span className="art-chip">
            <Icon name="key" size={12} />
            qbsetup_••••••••
          </span>
          {[0, 1].map((i) => (
            <div key={i} className="art-card art-rack">
              <span className={`art-led ${i === 0 ? "is-on" : ""}`} />
              <span className="art-slots">
                <span />
                <span />
                <span />
              </span>
              <Icon name="server" size={18} className="art-muted" />
            </div>
          ))}
        </div>
      );
    case "account": {
      const who = displayName({ name: name ?? "", email: email ?? "" });
      return (
        <div className="art-card art-account">
          <Avatar name={who || "Admin"} size={54} />
          <div className="art-account-who">
            <span className="art-name">{who || "Admin"}</span>
            <span className="art-sub">{email || "admin@example.com"}</span>
          </div>
          <div className="art-account-foot">
            <Badge tone="admin" icon="shield">
              ADMIN
            </Badge>
            <span className="art-mono">QBT-••••-••••-••••</span>
          </div>
        </div>
      );
    }
    case "keys":
      return (
        <div className="art-card art-keys">
          <span className="art-key">
            <Icon name="key" size={54} />
          </span>
          <span className="art-mono">X25519 + ML-KEM-768</span>
          <span className="art-mono">Ed25519 + ML-DSA-65</span>
        </div>
      );
    case "recovery":
      return (
        <div className="art-kit">
          <span className="art-kit-email">{email}</span>
          <span className="art-kit-key">{recoveryKey ? `${recoveryKey.slice(0, 9)}-••••-••••` : "QBT1-••••-••••"}</span>
          <span className="art-kit-key art-kit-dim">••••-••••-••••-••••</span>
        </div>
      );
    case "email":
    case "sent":
      return (
        <div className="art-stack">
          <Envelope sent={kind === "sent"} />
          {provider && provider !== "skip" ? (
            <span className="art-chip">
              <ProviderLogo provider={provider} size={15} />
              {PROVIDER_NAMES[provider]}
            </span>
          ) : null}
        </div>
      );
    case "done":
      return (
        <span className="art-done">
          <Icon name="check" size={58} />
        </span>
      );
  }
}

function Envelope({ sent }: { sent: boolean }) {
  return (
    <div className="art-envelope">
      <svg viewBox="0 0 220 150" className="art-envelope-svg">
        <rect x="1" y="1" width="218" height="148" rx="16" className="art-env-body" />
        <path d="M14 18 L110 86 L206 18" className="art-env-flap" />
        <path d="M14 134 L84 72 M206 134 L136 72" className="art-env-fold" />
      </svg>
      {sent ? (
        <span className="art-envelope-check">
          <Icon name="check" size={20} />
        </span>
      ) : null}
    </div>
  );
}
