// Screenshots every dashboard screen in light and dark at desktop and phone sizes, against the
// dev server (npm run dev). Drives headless Chrome over the DevTools protocol with Node's own
// WebSocket, so it needs no extra packages.
//   node scripts/screenshots.mjs <out-dir> [base-url] [setup-base-url]
// The setup wizard needs a second dev server on a fresh mock (MOCK_FRESH=1, which plays a
// self-hosted server); pass its URL as setup-base-url, e.g.
//   MOCK_PORT=8789 PORT=5174 MOCK_FRESH=1 npm run dev     then     ... screenshots http://localhost:5173 http://localhost:5174
// SETS picks what to shoot (default all): dashboard (the original screens, 1280x800 and phone),
// setup, magic, admin (1440x900 and phone).
import { spawn } from "node:child_process";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const OUT = process.argv[2] ?? "screenshots";
const BASE = process.argv[3] ?? "http://localhost:5173";
const SETUP_BASE = process.argv[4] ?? null;
const SETUP_TOKEN = process.env.MOCK_SETUP_TOKEN ?? "qbsetup_mockfirstrun0000000000000000";
const SETS = (process.env.SETS ?? "dashboard,setup,magic,admin").split(",");
const WIDE = [
  { name: "wide", width: 1440, height: 900, mobile: false },
  { name: "phone", width: 390, height: 844, mobile: true },
];
const CHROME = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const PASSWORD = "correct horse battery staple";
const SIZES = [
  { name: "desktop", width: 1280, height: 800, mobile: false },
  { name: "phone", width: 390, height: 844, mobile: true },
];
const THEMES = ["light", "dark"];

await mkdir(OUT, { recursive: true });

// Sign in through the dev proxy the way the SPA does, and keep the session cookie.
async function session(email) {
  const { deriveAuthKey } = await import("../src/dashboard/auth/derive.ts");
  const h = { "content-type": "application/json", origin: BASE, "x-qubit-web": "1" };
  const pre = await (await fetch(`${BASE}/api/v1/auth/prelogin`, { method: "POST", headers: h, body: JSON.stringify({ email }) })).json();
  const auth_key = await deriveAuthKey(PASSWORD, pre.kdf_salt, pre.kdf);
  const res = await fetch(`${BASE}/api/v1/auth/login`, { method: "POST", headers: h, body: JSON.stringify({ email, auth_key, device: "Web" }) });
  const cookie = res.headers.getSetCookie().find((c) => c.startsWith("qubit_session="));
  return cookie.split(";")[0].split("=")[1];
}

async function orgsOf(token) {
  return (await fetch(`${BASE}/api/v1/orgs`, { headers: { cookie: `qubit_session=${token}` } })).json();
}

const profile = await mkdtemp(join(tmpdir(), "qubit-shots-"));
const chrome = spawn(CHROME, ["--headless=new", "--remote-debugging-port=9333", `--user-data-dir=${profile}`, "--no-first-run", "--hide-scrollbars", "about:blank"], { stdio: "ignore" });
let version;
for (let i = 0; i < 50 && !version; i++) {
  await sleep(200);
  version = await fetch("http://127.0.0.1:9333/json/version").then((r) => r.json()).catch(() => null);
}
const ws = new WebSocket(version.webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener("open", r, { once: true }));
let nextId = 1;
const pending = new Map();
ws.addEventListener("message", (e) => {
  const msg = JSON.parse(e.data);
  if (msg.id && pending.has(msg.id)) {
    pending.get(msg.id)(msg);
    pending.delete(msg.id);
  }
});
const send = (method, params = {}, sessionId) =>
  new Promise((resolve, reject) => {
    const id = nextId++;
    pending.set(id, (m) => (m.error ? reject(new Error(`${method}: ${m.error.message}`)) : resolve(m.result)));
    ws.send(JSON.stringify({ id, method, params, sessionId }));
  });

const { targetId } = await send("Target.createTarget", { url: "about:blank" });
const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
const page = (m, p) => send(m, p, sessionId);
await page("Page.enable");
await page("Network.enable");

const evaluate = async (expr) => (await page("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true })).result.value;

async function waitFor(expr, ms = 8000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await evaluate(`!!(${expr})`)) {
      return true;
    }
    await sleep(100);
  }
  console.warn(`  timed out waiting for ${expr}`);
  return false;
}

async function setup(size, theme) {
  await page("Emulation.setDeviceMetricsOverride", { width: size.width, height: size.height, deviceScaleFactor: 2, mobile: size.mobile });
  await page("Emulation.setTouchEmulationEnabled", { enabled: size.mobile });
  await page("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: theme }, { name: "prefers-reduced-motion", value: "reduce" }] });
}

async function go(path, ready, base = BASE) {
  if (path.includes("#")) {
    // A link with a #token is read on load; from the same path Chrome would only change the hash.
    await page("Page.navigate", { url: "about:blank" });
    await sleep(100);
  }
  await page("Page.navigate", { url: base + path });
  await sleep(400);
  await waitFor(`document.querySelector(${JSON.stringify(ready)})`);
  await sleep(350);
}

async function shoot(name, full = false) {
  let clip;
  if (full) {
    const h = await evaluate("document.documentElement.scrollHeight");
    const w = await evaluate("document.documentElement.clientWidth");
    clip = { x: 0, y: 0, width: w, height: Math.min(h, 4000), scale: 1 };
  }
  const { data } = await page("Page.captureScreenshot", { format: "png", captureBeyondViewport: full, clip });
  const file = join(OUT, `${name}.png`);
  await writeFile(file, Buffer.from(data, "base64"));
  console.log(file);
}

const click = (sel) => evaluate(`document.querySelector(${JSON.stringify(sel)})?.click()`);

async function setCookie(token) {
  // Leave the page first: a request still in flight there could clear the new cookie on its 401.
  await page("Page.navigate", { url: "about:blank" });
  await sleep(100);
  await page("Network.clearBrowserCookies");
  if (token) {
    await page("Network.setCookie", { name: "qubit_session", value: token, url: BASE, httpOnly: true, secure: true, sameSite: "Lax" });
  }
}

const dash = SETS.includes("dashboard");
const ada = dash ? await session("ada@acme.dev") : null;
const sam = dash ? await session("sam@example.com") : null;
const orgs = dash ? await orgsOf(ada) : [];
const byName = Object.fromEntries(orgs.map((o) => [o.name, o.id]));
const ROWS = ".row:not(.row-skeleton), .empty, .plan-summary:not([aria-busy]) h2";

// Type into the field labelled `label` the way a person does (React sees an input event).
const fill = (label, value, root = "document") =>
  evaluate(`(() => {
    const f = [...${root}.querySelectorAll('.field')].find((f) => f.querySelector('.field-label, label')?.textContent.trim() === ${JSON.stringify(label)});
    const i = f?.querySelector('input');
    if (!i) return false;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(i, ${JSON.stringify(value)});
    i.dispatchEvent(new Event('input', { bubbles: true }));
    return true;
  })()`);
const press = (text, scope = "") =>
  evaluate(`(() => { const b = [...document.querySelectorAll(${JSON.stringify(`${scope} button, ${scope} a.btn`)})].find((b) => b.textContent.trim() === ${JSON.stringify(text)}); b?.click(); return !!b; })()`);
const settle = (ms = 350) => sleep(ms);

for (const size of SETS.includes("dashboard") ? SIZES : []) {
  for (const theme of THEMES) {
    const tag = `${size.name}-${theme}`;
    if (process.env.ONLY && !process.env.ONLY.split(",").includes(tag)) {
      continue;
    }
    await setup(size, theme);

    await setCookie(null);
    await go("/signin", ".signin-card");
    await shoot(`signin-${tag}`);
    await evaluate(`(() => { const b = document.querySelector('.signin-form button[type=submit]'); b.click(); })()`);
    await sleep(200);
    await shoot(`signin-errors-${tag}`);

    await setCookie(ada);
    await go(`/orgs/${byName.Acme}/members`, ROWS);
    await shoot(`members-${tag}`, size.mobile);

    await evaluate(`document.querySelector('.row-member [aria-label="Member actions"]')?.click()`);
    await sleep(250);
    if (!size.mobile) {
      await evaluate(`(() => { const t = document.querySelector('.menu [aria-haspopup=menu]'); t.dispatchEvent(new PointerEvent('pointerenter', { bubbles: true, pointerType: 'mouse' })); t.parentElement.dispatchEvent(new PointerEvent('pointerenter', { pointerType: 'mouse' })); t.click(); })()`);
    } else {
      await click(".menu [aria-haspopup=menu]");
    }
    await sleep(300);
    await shoot(`members-menu-${tag}`);
    await evaluate(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))`);
    await sleep(150);

    await click(".page-actions .btn-create");
    await waitFor("document.querySelector('.modal')");
    await sleep(300);
    await shoot(`invite-${tag}`);
    await evaluate(`(() => { const i = document.querySelector('.modal input'); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set; set.call(i, 'not-an-email'); i.dispatchEvent(new Event('input', { bubbles: true })); i.blur(); })()`);
    await sleep(200);
    await shoot(`invite-error-${tag}`);
    await evaluate(`(() => { const i = document.querySelector('.modal input'); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set; set.call(i, 'river.song.${tag}@acme.dev'); i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    await click(".modal-foot .btn-create");
    await waitFor("document.querySelector('.result')");
    await sleep(300);
    await shoot(`invite-created-${tag}`);
    await evaluate(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))`);
    await sleep(200);

    await go(`/orgs/${byName.Acme}/members`, ROWS);
    await evaluate(`[...document.querySelectorAll('.row-member')].find((r) => r.textContent.includes('Ken Thompson'))?.querySelector('[aria-label="Member actions"]')?.click()`);
    await sleep(200);
    await evaluate(`[...document.querySelectorAll('.menu .menu-row')].find((b) => b.textContent.includes('Remove'))?.click()`);
    await sleep(350);
    await shoot(`remove-${tag}`);
    await evaluate(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))`);

    await go(`/orgs/${byName.Northwind}/members`, ROWS);
    await click(".page-actions .btn-create");
    await waitFor("document.querySelector('.modal input')");
    await evaluate(`(() => { const i = document.querySelector('.modal input'); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set; set.call(i, 'pat@northwind.io'); i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    await click(".modal-foot .btn-create");
    await waitFor("document.querySelector('.modal .error-line')");
    await sleep(250);
    await shoot(`invite-plan-required-${tag}`);
    await evaluate(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))`);

    for (const [org, label] of [["Acme", "business"], ["Northwind", "free"], ["Globex", "past-due"], ["Initech", "ending"], ["Umbrella", "override-member"], ["Hooli", "free-canceled"]]) {
      await go(`/orgs/${byName[org]}/billing`, ROWS);
      await shoot(`billing-${label}-${tag}`, size.mobile);
    }

    await go(`/orgs/${byName.Acme}/audit`, ROWS);
    await shoot(`audit-${tag}`, size.mobile);

    await go("/account", ".profile-hero");
    await sleep(300);
    await shoot(`account-${tag}`);

    await evaluate(`document.querySelector('.avatar-btn')?.click()`);
    await sleep(250);
    await shoot(`account-menu-${tag}`);

    if (size.mobile) {
      await evaluate(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))`);
      await click('.mobile-only[aria-label="Menu"]');
      await sleep(250);
      await shoot(`nav-menu-${tag}`);
    } else {
      await evaluate(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))`);
      await click(".org-pill");
      await sleep(250);
      await shoot(`org-switcher-${tag}`);
    }

    await setCookie(sam);
    await go("/orgs", ".empty");
    await shoot(`no-orgs-${tag}`);
  }
}

// ------------------------------------------------------------------ Setup wizard (fresh server)

async function wizard(tag) {
  const B = SETUP_BASE;
  await fetch(`${B}/api/v1/__mock/reset`, { method: "POST", headers: { "x-qubit-web": "1", origin: B, "content-type": "application/json" }, body: "{}" });
  await page("Network.clearBrowserCookies");

  await go("/setup", ".setup-modal input", B);
  await shoot(`setup-token-missing-${tag}`);
  await fill("Setup token", "qbsetup_wrongtoken000000");
  await press("Continue", ".setup-modal");
  await waitFor("document.querySelector('.setup-modal .field-error')");
  await settle(200);
  await shoot(`setup-token-invalid-${tag}`);

  await go(`/setup#token=${SETUP_TOKEN}`, ".setup-modal .field-ok:not(.is-busy)", B);
  await shoot(`setup-token-${tag}`);
  await press("Continue", ".setup-modal");
  await waitFor("document.querySelector('.art-account')");
  await settle();
  await press("Create account", ".setup-modal");
  await settle(200);
  await shoot(`setup-account-errors-${tag}`);
  await fill("Name", "Ada Lovelace");
  await fill("Email", "ada@acme.dev");
  await fill("Master password", PASSWORD);
  await fill("Confirm", PASSWORD);
  await settle(200);
  await shoot(`setup-account-${tag}`);
  await press("Create account", ".setup-modal");
  await waitFor("document.querySelector('.art-keys')", 2000);
  await shoot(`setup-keys-${tag}`);
  await waitFor("document.querySelector('.kit-key')", 20000);
  await settle();
  await shoot(`setup-recovery-${tag}`);
  await evaluate("document.querySelector('.check-row').click()");
  await settle(150);
  await shoot(`setup-recovery-saved-${tag}`);
  await press("Continue", ".setup-modal");
  await waitFor("document.querySelector('.segmented')");
  await settle();
  await shoot(`setup-email-ses-${tag}`);
  await evaluate(`[...document.querySelectorAll('.picker')][0]?.click()`);
  await settle(300);
  await shoot(`setup-email-ses-regions-${tag}`);
  await evaluate("document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))");
  await fill("Access key ID", "AKIAZ7QUBITMOCK4EXAM");
  await fill("Secret access key", "wrong");
  await fill("From", "Qubit <noreply@unverified.example>");
  await press("Save", ".setup-modal");
  await waitFor("document.querySelector('.setup-modal .error-line')");
  await settle(200);
  await shoot(`setup-email-error-${tag}`);
  await press("SMTP", ".setup-modal");
  await settle();
  await fill("Host", "smtp.acme.dev");
  await fill("User name", "qubit");
  await fill("Password", "app-password");
  await settle(200);
  await shoot(`setup-email-smtp-${tag}`);
  await press("Skip", ".setup-modal");
  await settle();
  await shoot(`setup-email-skip-${tag}`);
  await press("Amazon SES", ".setup-modal");
  await settle(200);
  await fill("Access key ID", "AKIAZ7QUBITMOCK4EXAM");
  await fill("Secret access key", "mock-secret-access-key");
  await fill("From", "Qubit <noreply@unverified.example>");
  await press("Save", ".setup-modal");
  await waitFor("document.querySelector('.art-envelope') && !document.querySelector('.segmented')");
  await settle();
  await shoot(`setup-test-${tag}`);
  await press("Send test", ".setup-modal");
  await waitFor("document.querySelector('.setup-modal .error-line')");
  await settle(200);
  await shoot(`setup-test-failed-${tag}`);
  await press("Back", ".setup-modal");
  await waitFor("document.querySelector('.segmented')");
  await settle(200);
  await fill("From", "Qubit <noreply@acme.dev>");
  await press("Save", ".setup-modal");
  await waitFor("document.querySelector('.art-envelope') && !document.querySelector('.segmented')");
  await press("Send test", ".setup-modal");
  await waitFor("document.querySelector('.setup-modal .result-head')");
  await settle();
  await shoot(`setup-test-sent-${tag}`);
  await press("Continue", ".setup-modal");
  await waitFor("document.querySelector('.art-done')");
  await settle();
  await shoot(`setup-done-${tag}`);
  await go("/setup", ".setup-modal", B);
  await shoot(`setup-already-${tag}`);
}

// ------------------------------------------------------------------ Email sign-in links

async function magic(tag) {
  await setCookie(null);
  await go("/signin", ".signin-card");
  await shoot(`signin-magic-offer-${tag}`);
  await press("Email me a link", ".signin-card");
  await settle(200);
  await fill("Email", "ada@acme.dev");
  await shoot(`signin-magic-form-${tag}`);
  await press("Send link", ".signin-card");
  await waitFor("document.querySelector('.signin-result')");
  await settle(200);
  await shoot(`signin-magic-sent-${tag}`);
  await go("/signin/magic#token=qbm_demo_grace", ".signin-form");
  await shoot(`signin-magic-totp-${tag}`);
  await go("/signin/magic#token=qbm_expired", ".signin-result");
  await shoot(`signin-magic-invalid-${tag}`);
  await go("/signin/magic#token=qbm_demo_ada", ".page-title");
  await shoot(`signin-magic-done-${tag}`);
}

// ------------------------------------------------------------------ Server (admin)

async function admin(tag, ada) {
  const restore = () =>
    fetch(`${BASE}/api/v1/admin/email`, {
      method: "PUT",
      headers: { "content-type": "application/json", "x-qubit-web": "1", origin: BASE, cookie: `qubit_session=${ada}` },
      body: JSON.stringify({ provider: "ses", region: "eu-west-1", access_key_id: "AKIAZ7QUBITMOCK4EXAM", secret_access_key: "mock-secret", from: "Qubit <noreply@acme.dev>" }),
    });
  await restore();
  await setCookie(ada);
  await go("/admin", ".stats .stat-value");
  await shoot(`admin-${tag}`, true);
  await press("Send test", ".section-head");
  await waitFor("[...document.querySelectorAll('.section-head .btn')].some((b) => b.textContent.includes('Sent'))");
  await shoot(`admin-test-sent-${tag}`);
  await press("Edit", ".section-head");
  await waitFor("document.querySelector('.modal .segmented')");
  await settle();
  await shoot(`admin-edit-${tag}`);
  await press("SMTP", ".modal");
  await settle();
  await shoot(`admin-edit-smtp-${tag}`);
  await fill("Host", "unreachable.acme.dev", "document.querySelector('.modal')");
  await fill("From", "noreply@acme.dev", "document.querySelector('.modal')");
  await press("Save", ".modal");
  await waitFor("document.querySelector('.modal .error-line')");
  await settle(200);
  await shoot(`admin-edit-error-${tag}`);
  await press("Cancel", ".modal");
  await settle(250);
  await press("Remove", ".section-head");
  await waitFor("document.querySelector('.modal')");
  await settle();
  await shoot(`admin-remove-${tag}`);
  await press("Remove", ".modal");
  await waitFor("document.querySelector('.settings .empty')");
  await settle(200);
  await shoot(`admin-empty-${tag}`, true);
  await restore();

  // An email link's web session can read but not change the provider.
  const r = await fetch(`${BASE}/api/v1/auth/magic/finish`, { method: "POST", headers: { "content-type": "application/json", "x-qubit-web": "1", origin: BASE }, body: JSON.stringify({ token: "qbm_demo_ada" }) });
  const web = r.headers.getSetCookie().find((c) => c.startsWith("qubit_session=")).split(";")[0].split("=")[1];
  await setCookie(web);
  await go("/admin", ".stats .stat-value");
  await shoot(`admin-web-session-${tag}`, true);
}

const adaFull = SETS.includes("admin") ? await session("ada@acme.dev") : null;
for (const size of WIDE) {
  for (const theme of THEMES) {
    const tag = `${size.name}-${theme}`;
    if (process.env.ONLY && !process.env.ONLY.split(",").includes(tag)) {
      continue;
    }
    await setup(size, theme);
    if (SETS.includes("setup") && SETUP_BASE) {
      await wizard(tag);
    }
    if (SETS.includes("magic")) {
      await magic(tag);
    }
    if (SETS.includes("admin")) {
      await admin(tag, adaFull);
    }
  }
}

ws.close();
chrome.kill();
