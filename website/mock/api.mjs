// A mock of the Qubit server's /api/v1 (crates/qubit-server/src/api) plus the billing, first-run
// setup, email-provider and magic-link contracts, with Bearer sessions like the real one.
// Request -> Response, so it can sit behind the Worker's proxy code in dev, answer plain HTTP as
// an upstream for the site (npm start), or play a self-hosted server (mock/server.mjs --self-hosted).
//
// Fresh server (fresh: true): no accounts, /server says setup_needed and the setup token is
// `setupToken`. Email failures to try: an SES secret or SMTP password "wrong" (535), an SMTP host
// with "unreachable" in it (connection refused); a From address at unverified.example makes the
// test email bounce (554). Magic links: qbm_demo_ada signs in as Ada (reusable), qbm_demo_grace
// asks for the two-factor code (123456); real ones are printed to the console.
import { randomBytes, randomUUID } from "node:crypto";
import { deriveAuthKey } from "../src/dashboard/auth/derive.ts";
import { buildState, KDF, loadPublicKeys, PASSWORD, TOTP_CODE } from "./fixtures.mjs";

const SES_REGIONS = new Set("us-east-1 us-east-2 us-west-1 us-west-2 ca-central-1 eu-west-1 eu-west-2 eu-west-3 eu-central-1 eu-north-1 eu-south-1 ap-south-1 ap-northeast-1 ap-northeast-2 ap-northeast-3 ap-southeast-1 ap-southeast-2 sa-east-1 me-south-1 af-south-1 il-central-1".split(" "));

export async function createMockApi({
  billing = true,
  siteOrigin = "http://localhost:5173",
  priceCents = 6000,
  memberLimit = 1,
  fresh = false,
  setupToken = "qbsetup_mockfirstrun0000000000000000",
  emailMode = "settings",
} = {}) {
  let state = fresh ? { users: {}, orgs: [] } : buildState();
  const publicKeys = await loadPublicKeys();
  // token -> { userId, scope: "full" | "web" }; web sessions come from email links.
  const sessions = new Map();
  const authKeys = new Map();
  for (const u of Object.values(state.users)) {
    authKeys.set(u.id, await deriveAuthKey(PASSWORD, u.salt, KDF));
  }
  if (state.users.ada) {
    state.users.ada.is_admin = true;
  }
  const emailFor = (mode) =>
    mode === "env"
      ? { source: "env", provider: "smtp", from: "Qubit <noreply@acme.dev>" }
      : mode === "none" || fresh
        ? null
        : { source: "settings", provider: "ses", region: "eu-west-1", access_key_id: "AKIAZ7QUBITMOCK4EXAM", secret: "mock-secret", from: "Qubit <noreply@acme.dev>" };
  let email = emailFor(emailMode);
  const magic = new Map();
  let token = setupToken;
  if (fresh) {
    console.log(`First-run setup: open ${siteOrigin}/setup#token=${token}`);
  }
  const reset = () => {
    state = { users: {}, orgs: [] };
    sessions.clear();
    authKeys.clear();
    email = null;
    token = setupToken;
  };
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
      member: { user_id: u.id, email: u.email, name: u.name, role: m.role, status: m.status, key_fingerprint: "QBT-D96C-A4A3-A49E-D0FE-75CD", joined_at: m.joined_at, avatar_url: avatarUrl(u) },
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
  const avatarUrl = (u) => (u.avatar ? `/api/v1/users/${u.id}/avatar?v=${u.avatar.updated_at}` : undefined);
  const accountView = (u) => ({ user_id: u.id, email: u.email, name: u.name, totp_enabled: u.totp, public_keys: publicKeys, kdf_salt: u.salt, kdf: KDF, is_admin: !!u.is_admin, avatar_url: avatarUrl(u) });
  // Email changes waiting for their link: token -> { userId, email, expires }.
  const emailChanges = new Map();
  const AVATAR_TYPES = { "image/png": [0x89, 0x50, 0x4e, 0x47], "image/jpeg": [0xff, 0xd8, 0xff], "image/webp": [0x52, 0x49, 0x46, 0x46] };
  const session = (u, scope) => {
    const t = `qbs_${randomBytes(32).toString("base64url")}`;
    sessions.set(t, { userId: u.id, scope });
    return { token: t, expires_at: new Date(Date.now() + 7 * 86_400_000).toISOString(), account: accountView(u) };
  };
  const emailView = (web) => {
    const base = { editable: email?.source !== "env", password_required: web };
    if (!email) {
      return { configured: false, source: null, provider: null, from: null, ...base };
    }
    if (email.source === "env") {
      return { configured: true, source: "env", provider: "smtp", from: email.from, ...base };
    }
    return {
      configured: true,
      source: "settings",
      provider: email.provider,
      from: email.from,
      ses: email.provider === "ses" ? { region: email.region, access_key_id: email.access_key_id } : null,
      smtp: email.provider === "smtp" ? { host: email.host, port: email.port, security: email.security, username: email.username ?? null } : null,
      ...base,
    };
  };
  const validateEmail = (b, prev) => {
    const from = String(b?.from ?? "").trim();
    const addr = /<([^<>]+)>$/.exec(from)?.[1] ?? from;
    if (!/^[^@\s]+@[^.\s][^\s]*\.[^\s]+$/.test(addr)) {
      return err(400, "bad_request", "from: invalid email address");
    }
    if (b?.provider === "ses") {
      if (!SES_REGIONS.has(b.region)) {
        return err(400, "bad_request", "region: not an SES region");
      }
      if (!/^[A-Z0-9]{16,128}$/.test(b.access_key_id ?? "")) {
        return err(400, "bad_request", "access_key_id: invalid");
      }
      const secret = b.secret_access_key ?? (prev?.provider === "ses" ? prev.secret : null);
      if (!secret) {
        return err(400, "bad_request", "secret_access_key: required");
      }
      return { source: "settings", provider: "ses", region: b.region, access_key_id: b.access_key_id, secret, from };
    }
    if (b?.provider === "smtp") {
      const port = Number(b.port);
      if (!b.host || !(port >= 1 && port <= 65535) || !["tls", "starttls", "none"].includes(b.security)) {
        return err(400, "bad_request", "host, port and security are required");
      }
      const password = b.password ?? (prev?.provider === "smtp" ? prev.password : undefined);
      return { source: "settings", provider: "smtp", host: b.host, port, security: b.security, username: b.username ?? null, password, from };
    }
    return err(400, "bad_request", "provider must be ses or smtp");
  };
  const audit = (o, me, action, target) => o.audit.unshift({ id: randomUUID(), actor_email: me.email, action, target, ip: "127.0.0.1", at: new Date().toISOString() });

  return async function handle(request) {
    const url = new URL(request.url);
    const path = url.pathname.replace(/^\/api\/v1/, "");
    const method = request.method;
    const body = method === "GET" || method === "HEAD" ? null : await request.json().catch(() => null);
    await new Promise((r) => setTimeout(r, 120 + Math.random() * 180));

    if (path === "/__mock/reset" && method === "POST") {
      reset();
      return ok();
    }
    const setupNeeded = Object.keys(state.users).length === 0;
    if (path === "/server" && method === "GET") {
      return json(200, {
        version: "0.3.1",
        signups_allowed: true,
        public_url: fresh ? siteOrigin : "https://cloud.usequbit.app",
        smtp_enabled: !!email,
        billing: billing && !fresh,
        setup_needed: setupNeeded,
        magic_link: !!email,
        web_url: siteOrigin,
      });
    }
    if (path === "/setup/check" && method === "POST") {
      if (!setupNeeded) {
        return err(409, "setup_done", "this server is already set up");
      }
      return body?.token === token ? ok() : err(401, "setup_token_invalid", "the setup token is wrong or expired");
    }
    if (path === "/setup/account" && method === "POST") {
      if (!setupNeeded) {
        return err(409, "setup_done", "this server is already set up");
      }
      if (request.headers.get("x-qubit-setup") !== token) {
        return err(401, "setup_token_invalid", "the setup token is wrong or expired");
      }
      const problem = registerProblem(body);
      if (problem) {
        return err(400, "bad_request", problem);
      }
      const u = { id: body.user_id, name: body.name, email: body.email, salt: body.kdf_salt, totp: false, is_admin: true };
      state.users.admin = u;
      authKeys.set(u.id, body.auth_key);
      token = null;
      return json(200, session(u, "full"));
    }
    if (path === "/auth/magic/start" && method === "POST") {
      if (!email) {
        return err(409, "email_not_configured", "email sign-in isn't set up on this server");
      }
      const u = byEmail(String(body?.email ?? "").trim().toLowerCase());
      if (u) {
        const t = `qbm_${randomBytes(24).toString("base64url")}`;
        magic.set(t, { userId: u.id, expires: Date.now() + 15 * 60_000 });
        console.log(`magic link for ${u.email}: ${siteOrigin}/signin/magic#token=${t}`);
      }
      return ok();
    }
    if (path === "/auth/magic/finish" && method === "POST") {
      const t = String(body?.token ?? "");
      const demo = t === "qbm_demo_ada" ? byEmail("ada@acme.dev") : t === "qbm_demo_grace" ? byEmail("grace@acme.dev") : null;
      const link = magic.get(t);
      const u = demo ?? (link && link.expires > Date.now() ? byId(link.userId) : null);
      if (!u) {
        return err(401, "magic_link_invalid", "this sign-in link expired or was already used");
      }
      if (u.totp) {
        if (!body.totp) {
          return err(401, "totp_required", "enter the 6-digit code from your authenticator app");
        }
        if (body.totp !== TOTP_CODE) {
          return err(401, "totp_invalid", "the two-factor code is wrong or was already used");
        }
      }
      magic.delete(t);
      return json(200, session(u, "web"));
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
      return json(200, session(u, "full"));
    }

    // POST /account/email/confirm: the emailed token is the proof, so no session is needed.
    if (path === "/account/email/confirm" && method === "POST") {
      const change = emailChanges.get(String(body?.token ?? ""));
      if (!change || change.expires < Date.now()) {
        return err(400, "email_link_invalid", "this link has expired or was already used");
      }
      if (Object.values(state.users).some((x) => x.email === change.email)) {
        return err(409, "email_taken", "another account already uses that email");
      }
      emailChanges.delete(String(body.token));
      byId(change.userId).email = change.email;
      return json(200, { email: change.email });
    }

    const auth = request.headers.get("authorization") ?? "";
    const current = sessions.get(auth.replace(/^Bearer\s+/i, ""));
    const me = current && byId(current.userId);
    if (!me) {
      return err(401, "unauthorized", "session expired or invalid; sign in again");
    }

    if (path === "/auth/logout" && method === "POST") {
      sessions.delete(auth.replace(/^Bearer\s+/i, ""));
      return ok();
    }
    if (path === "/account" && method === "GET") {
      return json(200, accountView(me));
    }
    if (path === "/account/name" && method === "PUT") {
      const name = String(body?.name ?? "").trim();
      if (!name || [...name].length > 100 || /[\u0000-\u001f\u007f]/.test(name)) {
        return err(400, "bad_request", "name must be 1-100 printable characters");
      }
      me.name = name;
      return json(200, accountView(me));
    }
    if (path === "/account/avatar" && method === "PUT") {
      const magic = AVATAR_TYPES[body?.content_type];
      const bytes = Buffer.from(String(body?.data ?? ""), "base64");
      if (!magic || !magic.every((b, i) => bytes[i] === b)) {
        return err(400, "bad_request", "the picture must be a PNG, JPEG or WebP image");
      }
      if (bytes.length > 512 * 1024) {
        return err(400, "bad_request", "the picture must be 512 KB or smaller");
      }
      me.avatar = { content_type: body.content_type, bytes, updated_at: Date.now() };
      return json(200, { avatar_url: avatarUrl(me) });
    }
    if (path === "/account/avatar" && method === "DELETE") {
      delete me.avatar;
      return ok();
    }
    const avatarPath = /^\/users\/([^/]+)\/avatar$/.exec(path);
    if (avatarPath && method === "GET") {
      const u = byId(avatarPath[1]);
      const shares = u && (u.id === me.id || state.orgs.some((o) => o.members.some((m) => m.user_id === me.id) && o.members.some((m) => m.user_id === u.id)));
      if (!shares || !u.avatar) {
        return err(404, "not_found", "no picture");
      }
      return new Response(u.avatar.bytes, { status: 200, headers: { "content-type": u.avatar.content_type, "cache-control": "private, max-age=31536000, immutable" } });
    }
    if (path === "/account/email" && method === "POST") {
      if (current.scope === "web") {
        return err(403, "password_required", "sign in with your master password to change your email");
      }
      const next = String(body?.email ?? "").trim().toLowerCase();
      if (!/^[^@\s]+@[^.\s][^\s]*\.[^\s]+$/.test(next)) {
        return err(400, "bad_request", "invalid email address");
      }
      if (next === me.email) {
        return err(400, "bad_request", "that's already your email");
      }
      if (Object.values(state.users).some((x) => x.email === next)) {
        return err(409, "email_taken", "another account already uses that email");
      }
      const t = `qbe_${randomBytes(32).toString("base64url")}`;
      emailChanges.set(t, { userId: me.id, email: next, expires: Date.now() + 30 * 60_000 });
      console.log(`[mock] confirm ${next}: ${siteOrigin}/account?confirm_email=${t}`);
      return ok();
    }
    if (path === "/account/sessions/revoke-all" && method === "POST") {
      for (const [t, sess] of sessions) {
        if (sess.userId === me.id) {
          sessions.delete(t);
        }
      }
      return ok();
    }

    if (path.startsWith("/admin/")) {
      if (!me.is_admin) {
        return err(403, "forbidden", "only server administrators can do this");
      }
      const web = current.scope === "web";
      if (path === "/admin/overview" && method === "GET") {
        return json(200, {
          version: "0.3.1",
          users: Object.keys(state.users).length,
          orgs: state.orgs.length,
          signups_allowed: true,
          public_url: fresh ? siteOrigin : "https://cloud.usequbit.app",
          web_url: siteOrigin,
          email: emailView(web),
        });
      }
      if (path === "/admin/email" && method === "GET") {
        return json(200, emailView(web));
      }
      if (path === "/admin/email" && (method === "PUT" || method === "DELETE")) {
        if (email?.source === "env") {
          return err(409, "email_from_env", "email is set by the server's environment");
        }
        if (web) {
          return err(403, "password_required", "sign in with your master password to change this");
        }
        if (method === "DELETE") {
          email = null;
          return json(200, emailView(web));
        }
        const next = validateEmail(body, email);
        if (next.status) {
          return next;
        }
        await new Promise((r) => setTimeout(r, 500));
        if (next.secret === "wrong" || next.password === "wrong") {
          return err(422, "email_failed", next.provider === "ses" ? "535 Authentication Credentials Invalid" : "535 5.7.8 Username and Password not accepted");
        }
        if (next.host?.includes("unreachable")) {
          return err(422, "email_failed", `could not connect to ${next.host}:${next.port}: Connection refused (os error 61)`);
        }
        email = next;
        return json(200, emailView(web));
      }
      if (path === "/admin/email/test" && method === "POST") {
        if (!email) {
          return err(409, "email_not_configured", "no email provider is set up");
        }
        await new Promise((r) => setTimeout(r, 600));
        if (email.from.includes("unverified.example")) {
          return err(502, "email_failed", `554 Message rejected: Email address is not verified. The following identities failed the check in region ${(email.region ?? "us-east-1").toUpperCase()}: ${email.from}`);
        }
        console.log(`test email to ${body?.to ?? me.email} via ${email.provider}`);
        return ok();
      }
      return err(404, "not_found", `no route for ${method} ${url.pathname}`);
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

// The shape POST /auth/register (and /setup/account) checks, minus the signature (the Rust test
// in qubit-vault/src/registration.rs covers that): see crates/qubit-server/src/api/account.rs.
export function registerProblem(r) {
  const b64 = (v, field, min, max) => {
    if (typeof v !== "string" || !/^[A-Za-z0-9+/]*={0,2}$/.test(v)) {
      return `${field}: invalid base64`;
    }
    const n = Buffer.from(v, "base64").length;
    return n < min || n > max ? `${field}: wrong length` : null;
  };
  if (!r || typeof r !== "object") {
    return "body must be a RegisterRequest";
  }
  const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
  if (!uuid.test(r.user_id ?? "")) {
    return "user_id: not a v4 UUID";
  }
  if (!/^[^@\s]+@[^.\s][^\s]*\.[^\s]+$/.test(r.email ?? "") || r.email !== r.email.trim().toLowerCase()) {
    return "invalid email address";
  }
  if (!r.name?.trim() || [...r.name].length > 100) {
    return "name must be 1-100 printable characters";
  }
  const k = r.kdf ?? {};
  if (!(k.algorithm === "argon2id" && k.memory_kib >= 19456 && k.memory_kib <= 4194304 && k.iterations >= 2 && k.iterations <= 64 && k.parallelism >= 1 && k.parallelism <= 16)) {
    return "KDF parameters are too weak or invalid";
  }
  const pk = r.public_keys ?? {};
  const pv = r.personal_vault ?? {};
  const g = pv.grants?.[0] ?? {};
  return (
    b64(r.kdf_salt, "kdf_salt", 16, 64) ??
    b64(r.auth_key, "auth_key", 32, 32) ??
    b64(r.recovery_auth, "recovery_auth", 32, 32) ??
    b64(r.wrapped_user_key, "wrapped_user_key", 40, 256) ??
    b64(r.recovery_wrapped_user_key, "recovery_wrapped_user_key", 40, 256) ??
    b64(r.encrypted_private_keys, "encrypted_private_keys", 40, 1024) ??
    b64(pk.kem_x25519, "kem_x25519", 32, 32) ??
    b64(pk.kem_mlkem768, "kem_mlkem768", 1184, 1184) ??
    b64(pk.sig_ed25519, "sig_ed25519", 32, 32) ??
    b64(pk.sig_mldsa65, "sig_mldsa65", 1952, 1952) ??
    (!uuid.test(pv.id ?? "") || pv.name !== "Personal" || pv.grants?.length !== 1 ? "personal vault needs exactly one key grant" : null) ??
    (g.vault_id !== pv.id || g.user_id !== r.user_id || g.key_generation !== 1 || g.granted_by !== r.user_id
      ? "key grant does not match its vault, recipient, generation or granter"
      : null) ??
    b64(g.signature?.ed25519, "signature.ed25519", 64, 64) ??
    b64(g.signature?.mldsa65, "signature.mldsa65", 3309, 3309)
  );
}
