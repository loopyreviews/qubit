// Wire shapes from crates/qubit-vault/src/proto.rs and crates/qubit-model/src/lib.rs.
import type { KdfParams } from "../auth/derive.ts";
import type { PublicKeys } from "../auth/fingerprint.ts";

export type Role = "owner" | "admin" | "member" | "read_only";
export type MemberStatus = "accepted" | "confirmed";

export interface ServerInfo {
  version: string;
  signups_allowed: boolean;
  public_url: string | null;
  smtp_enabled: boolean;
  /** Being added: false on self-hosted servers without Stripe. Missing = false. */
  billing?: boolean;
  /** No accounts yet: every route goes to the first-run setup at /setup. */
  setup_needed?: boolean;
  /** Email sign-in links are available (email configured and the dashboard URL known). */
  magic_link?: boolean;
  web_url?: string | null;
}

export interface PreloginResponse {
  kdf_salt: string;
  kdf: KdfParams;
}

/** GET /account returns the AccountBundle (proto.rs), not AccountSummary. */
export interface Account {
  user_id: string;
  email: string;
  name: string;
  totp_enabled: boolean;
  public_keys: PublicKeys;
  /** Server administrator (set up the server, manages its email provider). */
  is_admin?: boolean;
  /** The uploaded profile picture (`/api/v1/users/{id}/avatar?v=…`); initials when absent. */
  avatar_url?: string;
}

export interface Org {
  id: string;
  name: string;
  my_role: Role;
  member_count: number;
  created_at: string;
}

export interface Member {
  user_id: string;
  email: string;
  name: string;
  role: Role;
  status: MemberStatus;
  key_fingerprint: string;
  joined_at: string;
  avatar_url?: string;
}

export interface MemberWithKeys {
  member: Member;
  public_keys: PublicKeys;
}

export interface Invite {
  id: string;
  org_id: string;
  org_name: string;
  email: string;
  role: Role;
  token: string;
  expires_at: string;
  accepted: boolean;
}

export interface InviteResponse {
  invite: Invite;
  link: string | null;
  emailed: boolean;
}

export interface AuditEvent {
  id: string;
  org_id: string | null;
  actor_email: string;
  action: string;
  target: string;
  ip: string | null;
  at: string;
}

export type BillingStatus = "active" | "trialing" | "past_due" | "unpaid" | "incomplete" | "paused" | "canceled";

export interface Billing {
  enabled: boolean;
  plan: "free" | "business";
  source: "free" | "subscription" | "override";
  status: BillingStatus | null;
  period_end: string | null;
  cancel_at_period_end: boolean;
  price_cents: number | null;
  currency?: string | null;
  members: number;
  member_limit: number | null;
  has_customer: boolean;
  can_manage: boolean;
}

export interface UrlResponse {
  url: string;
}

export function canManage(role: Role) {
  return role === "owner" || role === "admin";
}

// ------------------------------------------------------------------ First-run setup and admin

/** POST /setup/account and /auth/register body: built by the vault's own code (src/wasm). */
export type RegisterRequest = Record<string, unknown> & { email: string; name: string };

export type EmailProvider = "ses" | "smtp";
export type SmtpSecurity = "tls" | "starttls" | "none";

export interface EmailView {
  configured: boolean;
  source: "env" | "settings" | null;
  provider: EmailProvider | null;
  from: string | null;
  ses?: { region: string; access_key_id: string } | null;
  smtp?: { host: string; port: number; security: SmtpSecurity; username: string | null } | null;
  /** False when the server's environment sets it. */
  editable: boolean;
  /** An email-link (web) session: changes need a master-password sign-in. */
  password_required: boolean;
}

export type EmailSettings =
  | { provider: "ses"; region: string; access_key_id: string; secret_access_key?: string; from: string }
  | { provider: "smtp"; host: string; port: number; security: SmtpSecurity; username?: string; password?: string; from: string };

export interface AdminOverview {
  version: string;
  users: number;
  orgs: number;
  signups_allowed: boolean;
  public_url: string | null;
  web_url: string | null;
  email: EmailView;
}
