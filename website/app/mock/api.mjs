// A mock of the Qubit server's /api/v1 (crates/qubit-server/src/api) plus the billing contract,
// with Bearer sessions like the real one. Request -> Response, so it can sit behind the Worker's
// proxy code in dev or answer plain HTTP as an upstream for `wrangler dev`.
import { randomBytes, randomUUID } from "node:crypto";
import { deriveAuthKey } from "../src/auth/derive.ts";
import { buildState, KDF, loadPublicKeys, PASSWORD, TOTP_CODE } from "./fixtures.mjs";

export async function createMockApi({ billing = true, siteOrigin = "http://localhost:5173", priceCents = 6000, memberLimit = 1 } = {}) {
  const state = buildState();
  const publicKeys = await loadPublicKeys();
  const sessions = new Map();
  const authKeys = new Map();
  for (const u of Object.values(state.users)) {
    authKeys.set(u.id, await deriveAuthKey(PASSWORD, u.salt, KDF));
  }
  const byEmail = (email) => Object.values(state.users).find((u) => u.email === email);
  const byId = (id) => Object.values(state.users).find((u) => u.id === id);

  const json = (status, body) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  const err = (status, error, message) => json(status, { error, message });
  const ok = () => json(200, { ok: true });

  const orgView = (o, me) => {
    const m = o.members.find((x) => x.user_id === me.id);
    return { id: o.id, name: o.name, my_role: m.role, member_count: o.members.length, created_at: o.created_at };
  };
  const memberView = (m) => {
    const u = byId(m.user_id);
    return {
      member: { user_id: u.id, email: u.email, name: u.name, role: m.role, status: m.status, key_fingerprint: "QBT-D96C-A4A3-A49E-D0FE-75CD", joined_at: m.joined_at },
      public_keys: publicKeys,
    };
  };
  const inviteView = (o, i) => ({ id: i.id, org_id: o.id, org_name: o.name, email: i.email, role: i.role, token: i.token, expires_at: i.expires_at, accepted: false });
  const billingView = (o, role) => ({
    enabled: billing,
    plan: billing ? o.billing.plan : "business",
    source: billing ? o.billing.source : "override",
    status: billing ? o.billing.status : null,
    period_end: billing ? o.billing.period_end : null,
    cancel_at_period_end: billing ? o.billing.cancel_at_period_end : false,
    price_cents: billing ? priceCents : null,
    currency: "usd",
    members: o.members.length,
    member_limit: billing ? memberLimit : null,
    has_customer: billing ? o.billing.has_customer : false,
    can_manage: role === "owner" || role === "admin",
  });
  const audit = (o, me, action, target) => o.audit.unshift({ id: randomUUID(), actor_email: me.email, action, target, ip: "127.0.0.1", at: new Date().toISOString() });

  return async function handle(request) {
    const url = new URL(request.url);
    const path = url.pathname.replace(/^\/api\/v1/, "");
    const method = request.method;
    const body = method === "GET" || method === "HEAD" ? null : await request.json().catch(() => null);
    await new Promise((r) => setTimeout(r, 120 + Math.random() * 180));

    if (path === "/server" && method === "GET") {
      return json(200, { version: "0.3.1", signups_allowed: true, public_url: "https://cloud.usequbit.app", smtp_enabled: true, billing });
    }
    if (path === "/auth/prelogin" && method === "POST") {
      const u = byEmail(String(body?.email ?? "").trim().toLowerCase());
      return json(200, { kdf_salt: u ? u.salt : randomBytes(16).toString("base64"), kdf: KDF });
    }
    if (path === "/auth/login" && method === "POST") {
      const u = byEmail(String(body?.email ?? "").trim().toLowerCase());
      if (!u || authKeys.get(u.id) !== body?.auth_key) {
        return err(401, "invalid_credentials", "invalid email or password");
      }
      if (u.totp) {
        if (!body.totp) {
          return err(401, "totp_required", "enter the 6-digit code from your authenticator app");
        }
        if (body.totp !== TOTP_CODE) {
          return err(401, "totp_invalid", "the two-factor code is wrong or was already used");
        }
      }
      const token = `qbs_${randomBytes(32).toString("base64url")}`;
      const expires = new Date(Date.now() + 7 * 86_400_000).toISOString();
      sessions.set(token, u.id);
      return json(200, {
        token,
        expires_at: expires,
        account: { user_id: u.id, email: u.email, name: u.name, totp_enabled: u.totp, public_keys: publicKeys, kdf_salt: u.salt, kdf: KDF },
      });
    }

    const auth = request.headers.get("authorization") ?? "";
    const me = byId(sessions.get(auth.replace(/^Bearer\s+/i, "")));
    if (!me) {
      return err(401, "unauthorized", "session expired or invalid; sign in again");
    }

    if (path === "/auth/logout" && method === "POST") {
      sessions.delete(auth.replace(/^Bearer\s+/i, ""));
      return ok();
    }
    if (path === "/account" && method === "GET") {
      return json(200, { user_id: me.id, email: me.email, name: me.name, totp_enabled: me.totp, public_keys: publicKeys, kdf_salt: me.salt, kdf: KDF });
    }
    if (path === "/orgs" && method === "GET") {
      return json(200, state.orgs.filter((o) => o.members.some((m) => m.user_id === me.id)).map((o) => orgView(o, me)));
    }

    let m;
    if ((m = /^\/invites\/([0-9a-f-]+)$/.exec(path)) && method === "DELETE") {
      const o = state.orgs.find((x) => x.invites.some((i) => i.id === m[1]));
      if (!o) {
        return err(404, "not_found", "invite not found");
      }
      const role = o.members.find((x) => x.user_id === me.id)?.role;
      if (role !== "owner" && role !== "admin") {
        return err(403, "forbidden", "only owners and admins can do this");
      }
      const inv = o.invites.find((i) => i.id === m[1]);
      o.invites = o.invites.filter((i) => i.id !== m[1]);
      audit(o, me, "invite.revoked", inv.email);
      return ok();
    }

    m = /^\/orgs\/([0-9a-f-]+)(\/.*)?$/.exec(path);
    const org = m && state.orgs.find((o) => o.id === m[1]);
    const mine = org?.members.find((x) => x.user_id === me.id);
    if (!org || !mine) {
      return err(404, "not_found", "organization not found");
    }
    const rest = m[2] ?? "";
    const admin = mine.role === "owner" || mine.role === "admin";
    const needAdmin = () => (admin && mine.status === "confirmed" ? null : err(403, "forbidden", "only owners and admins can do this"));

    if (rest === "/members" && method === "GET") {
      return json(200, org.members.map(memberView));
    }
    if ((m = /^\/members\/([0-9a-f-]+)\/role$/.exec(rest)) && method === "PUT") {
      const denied = needAdmin();
      if (denied) {
        return denied;
      }
      const target = org.members.find((x) => x.user_id === m[1]);
      if (!target) {
        return err(404, "not_found", "member not found");
      }
      if ((body?.role === "owner" || target.role === "owner") && mine.role !== "owner") {
        return err(403, "forbidden", "only owners can grant or change the owner role");
      }
      if (target.role === "owner" && body.role !== "owner" && org.members.filter((x) => x.role === "owner").length <= 1) {
        return err(409, "last_owner", "an organization needs at least one owner; promote someone else first");
      }
      audit(org, me, "member.role_changed", `${byId(target.user_id).email}: ${target.role} -> ${body.role}`);
      target.role = body.role;
      return ok();
    }
    if ((m = /^\/members\/([0-9a-f-]+)\/remove$/.exec(rest)) && method === "POST") {
      const denied = needAdmin();
      if (denied) {
        return denied;
      }
      const target = org.members.find((x) => x.user_id === m[1]);
      if (!target) {
        return err(404, "not_found", "member not found");
      }
      if (target.status === "confirmed" && !(body?.rotations?.length > 0)) {
        return err(409, "conflict", "a key rotation for every org vault is required; refresh and retry");
      }
      org.members = org.members.filter((x) => x !== target);
      audit(org, me, "member.removed", byId(target.user_id).email);
      return ok();
    }
    if (rest === "/invites" && method === "GET") {
      return needAdmin() ?? json(200, org.invites.map((i) => inviteView(org, i)));
    }
    if (rest === "/invites" && method === "POST") {
      const denied = needAdmin();
      if (denied) {
        return denied;
      }
      const email = String(body?.email ?? "").trim().toLowerCase();
      if (!/^[^@\s]+@[^.\s][^\s]*\.[^\s]+$/.test(email)) {
        return err(400, "bad_request", "invalid email address");
      }
      if (body.role === "owner" && mine.role !== "owner") {
        return err(403, "forbidden", "only owners can invite owners");
      }
      if (org.members.some((x) => byId(x.user_id).email === email)) {
        return err(409, "conflict", "that person is already a member");
      }
      if (billing && org.billing.plan === "free" && org.members.length + org.invites.length >= memberLimit) {
        return err(402, "plan_required", "the Free plan covers one member; upgrade to Business to invite more");
      }
      const inv = { id: randomUUID(), token: `qbi_${randomBytes(24).toString("base64url")}`, email, role: body.role, expires_at: new Date(Date.now() + 7 * 86_400_000).toISOString() };
      org.invites.push(inv);
      audit(org, me, "member.invited", `${email} as ${body.role}`);
      return json(200, { invite: inviteView(org, inv), link: `https://cloud.usequbit.app/invite/${inv.token}`, emailed: !email.endsWith("@example.com") });
    }
    if (rest.startsWith("/audit") && method === "GET") {
      return needAdmin() ?? json(200, { events: org.audit.slice(0, Number(url.searchParams.get("limit") ?? 200)) });
    }
    if (rest === "/billing" && method === "GET") {
      return json(200, billingView(org, mine.role));
    }
    if ((rest === "/billing/checkout" || rest === "/billing/portal") && method === "POST") {
      if (!billing) {
        return err(404, "not_found", "billing is not enabled on this server");
      }
      const denied = needAdmin();
      if (denied) {
        return denied;
      }
      if (rest === "/billing/portal") {
        if (!org.billing.has_customer) {
          return err(409, "conflict", "this organization has no billing account yet");
        }
        return json(200, { url: `${siteOrigin}/orgs/${org.id}/billing` });
      }
      // "Stripe" succeeds; the webhook lands a few seconds later, so the page shows Confirming.
      setTimeout(() => {
        org.billing = { source: "subscription", plan: "business", status: "active", period_end: new Date(Date.now() + 30 * 86_400_000).toISOString(), cancel_at_period_end: false, has_customer: true };
      }, 3500);
      return json(200, { url: `${siteOrigin}/orgs/${org.id}/billing?checkout=success` });
    }
    return err(404, "not_found", `no route for ${method} ${url.pathname}`);
  };
}
