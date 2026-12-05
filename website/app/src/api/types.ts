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
  currency?: string;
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
