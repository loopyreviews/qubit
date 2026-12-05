// Fixture data for the mock Qubit API. Dev only: nothing under src/ imports this, so it never
// reaches the production bundle. One organization per billing state, so every screen can be
// reviewed by switching orgs.
import { randomUUID } from "node:crypto";

const DAY = 86_400_000;
const now = Date.now();
const iso = (ms) => new Date(ms).toISOString();

export const PASSWORD = "correct horse battery staple";
export const TOTP_CODE = "123456";

// Prelogin parameters: the client default (64 MiB, 3 passes, 4 lanes), like a real account.
export const KDF = { algorithm: "argon2id", memory_kib: 65536, iterations: 3, parallelism: 4 };

// Public keys of a real generated account (from scripts/kdf-vectors.json), shared by every
// fixture user so the profile page can compute a fingerprint.
export async function loadPublicKeys() {
  const { readFile } = await import("node:fs/promises");
  const v = JSON.parse(await readFile(new URL("../scripts/kdf-vectors.json", import.meta.url), "utf8"));
  return v.fingerprint.public_keys;
}

const user = (name, email, extra = {}) => ({
  id: randomUUID(),
  name,
  email,
  salt: Buffer.from(randomUUID().replace(/-/g, ""), "hex").toString("base64"),
  totp: false,
  ...extra,
});

export function buildState() {
  const users = {
    ada: user("Ada Lovelace", "ada@acme.dev"),
    grace: user("Grace Hopper", "grace@acme.dev", { totp: true }),
    linus: user("Linus Torvalds", "linus@acme.dev"),
    margaret: user("Margaret Hamilton", "margaret@acme.dev"),
    ken: user("Ken Thompson", "ken@acme.dev"),
    barbara: user("", "barbara@acme.dev"),
    dennis: user("Dennis Ritchie", "dennis@globex.io"),
    alan: user("Alan Turing", "alan@initech.com"),
    katherine: user("Katherine Johnson", "katherine@umbrella.co"),
    newbie: user("Sam Rivera", "sam@example.com"),
  };

  const member = (u, role, status = "confirmed", daysAgo = 30) => ({
    user_id: u.id,
    role,
    status,
    joined_at: iso(now - daysAgo * DAY - 3_600_000 * 5),
  });

  const sub = (extra) => ({
    source: "subscription",
    plan: "business",
    status: "active",
    period_end: iso(now + 19 * DAY),
    cancel_at_period_end: false,
    has_customer: true,
    ...extra,
  });
  const free = (extra = {}) => ({
    source: "free",
    plan: "free",
    status: null,
    period_end: null,
    cancel_at_period_end: false,
    has_customer: false,
    ...extra,
  });

  const orgs = [
    {
      id: randomUUID(),
      name: "Acme",
      created_at: iso(now - 220 * DAY),
      billing: sub(),
      members: [
        member(users.ada, "owner", "confirmed", 220),
        member(users.grace, "admin", "confirmed", 180),
        member(users.linus, "member", "confirmed", 92),
        member(users.margaret, "read_only", "confirmed", 40),
        member(users.ken, "member", "accepted", 1),
        member(users.barbara, "member", "confirmed", 12),
      ],
      invites: [
        { email: "jamie@acme.dev", role: "member", expires_at: iso(now + 6 * DAY + 3_600_000) },
        { email: "priya.raman@acme.dev", role: "admin", expires_at: iso(now + 2 * DAY + 3_600_000) },
      ],
    },
    { id: randomUUID(), name: "Northwind", created_at: iso(now - 9 * DAY), billing: free(), members: [member(users.ada, "owner", "confirmed", 9)], invites: [] },
    {
      id: randomUUID(),
      name: "Globex",
      created_at: iso(now - 400 * DAY),
      billing: sub({ status: "past_due", period_end: iso(now + 3 * DAY) }),
      members: [member(users.ada, "owner", "confirmed", 400), member(users.dennis, "admin", "confirmed", 300)],
      invites: [],
    },
    {
      id: randomUUID(),
      name: "Initech",
      created_at: iso(now - 120 * DAY),
      billing: sub({ cancel_at_period_end: true, period_end: iso(now + 11 * DAY) }),
      members: [member(users.alan, "owner", "confirmed", 120), member(users.ada, "admin", "confirmed", 60)],
      invites: [],
    },
    {
      id: randomUUID(),
      name: "Umbrella",
      created_at: iso(now - 600 * DAY),
      billing: { source: "override", plan: "business", status: null, period_end: null, cancel_at_period_end: false, has_customer: false },
      members: [member(users.katherine, "owner", "confirmed", 600), member(users.ada, "member", "confirmed", 30)],
      invites: [],
    },
    {
      id: randomUUID(),
      name: "Hooli",
      created_at: iso(now - 300 * DAY),
      billing: free({ status: "canceled", has_customer: true }),
      members: [member(users.ada, "owner", "confirmed", 300)],
      invites: [],
    },
  ];
  for (const o of orgs) {
    o.invites = o.invites.map((i) => ({ id: randomUUID(), token: `qbi_${randomUUID().replace(/-/g, "")}`, ...i }));
  }
  orgs[0].audit = auditFor(orgs[0], users);
  for (const o of orgs.slice(1)) {
    o.audit = [{ id: randomUUID(), actor_email: "ada@acme.dev", action: "org.created", target: o.name, ip: "203.0.113.24", at: o.created_at }];
  }
  return { users, orgs };
}

function auditFor(org, u) {
  const rows = [
    ["ada@acme.dev", "member.invited", "priya.raman@acme.dev as Admin", 0.2],
    ["ada@acme.dev", "member.invited", "jamie@acme.dev as Member", 1.1],
    ["ken@acme.dev", "member.accepted", "ken@acme.dev", 1.2],
    ["grace@acme.dev", "vault.key_rotated", "Production · generation 4", 2.4],
    ["grace@acme.dev", "member.removed", "eve@acme.dev", 2.5],
    ["linus@acme.dev", "ssh_cert.issued", "deploy@web-01.acme.internal · 8h", 3.1],
    ["linus@acme.dev", "ssh_cert.issued", "root@db-02.acme.internal · 1h", 4.6],
    ["ada@acme.dev", "member.role_changed", "margaret@acme.dev: Member -> Read only", 5],
    ["ada@acme.dev", "policy.updated", "Production SSH", 6.2],
    ["grace@acme.dev", "invite.revoked", "contractor@example.com", 7.3],
    ["barbara@acme.dev", "member.confirmed", "barbara@acme.dev", 12],
    ["ada@acme.dev", "vault.created", "Staging", 14],
    ["linus@acme.dev", "item.updated", "Host · bastion.acme.dev", 15.5],
    ["ada@acme.dev", "billing.subscribed", "Business", 31],
    ["ada@acme.dev", "org.created", org.name, 220],
  ];
  const ips = ["203.0.113.24", "198.51.100.7", "2001:db8::42", null];
  return rows.map(([actor, action, target, days], i) => ({
    id: randomUUID(),
    actor_email: actor,
    action,
    target,
    ip: ips[i % ips.length],
    at: iso(now - days * DAY),
  }));
}
