// Screenshots every dashboard screen in light and dark at desktop and phone sizes, against the
// dev server (npm run dev). Drives headless Chrome over the DevTools protocol with Node's own
// WebSocket, so it needs no extra packages.
//   node scripts/screenshots.mjs <out-dir> [base-url]
import { spawn } from "node:child_process";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const OUT = process.argv[2] ?? "screenshots";
const BASE = process.argv[3] ?? "http://localhost:5173";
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
  const { deriveAuthKey } = await import("../src/auth/derive.ts");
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

async function go(path, ready) {
  await page("Page.navigate", { url: BASE + path });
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
  await page("Network.clearBrowserCookies");
  if (token) {
    await page("Network.setCookie", { name: "qubit_session", value: token, url: BASE, httpOnly: true, secure: true, sameSite: "Lax" });
  }
}

const ada = await session("ada@acme.dev");
const sam = await session("sam@example.com");
const orgs = await orgsOf(ada);
const byName = Object.fromEntries(orgs.map((o) => [o.name, o.id]));
const ROWS = ".row:not(.row-skeleton), .empty, .plan-summary:not([aria-busy]) h2";

for (const size of SIZES) {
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

ws.close();
chrome.kill();
