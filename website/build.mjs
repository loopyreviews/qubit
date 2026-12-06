// Copies site/ to dist/, renaming every file under assets/ to name.<hash>.ext and
// rewriting references in HTML and CSS, so the Worker can cache assets/ forever.
// Then builds the dashboard (app/, Vite) into dist/app.html + dist/app-assets/ (hashed by Vite), and
// the blog (blog/, see blog/render.mjs) and the landing pages (pages/, see pages/render.mjs).
import { execSync } from "node:child_process";
import { createRequire } from "node:module";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { cp, mkdir, readdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { extname, join } from "node:path";
import { buildBlog } from "./blog/render.mjs";
import { writeLlmsFull } from "./pages/llms-full.mjs";
import { buildDownload } from "./pages/download.mjs";
import { buildPages, writeLlms } from "./pages/render.mjs";

const root = new URL(".", import.meta.url).pathname;
const src = join(root, "site");
const out = join(root, "dist");

await rm(out, { recursive: true, force: true });
await mkdir(out, { recursive: true });
await cp(src, out, { recursive: true });

// The dashboard's dependencies come first: its esbuild (through Vite) minifies the site's own CSS and JS.
const app = join(root, "app");
if (!existsSync(join(app, "node_modules"))) {
  execSync("npm ci", { cwd: app, stdio: "inherit" });
}
const { transform } = createRequire(join(app, "package.json"))("esbuild");

const assetsDir = join(out, "assets");
const names = (await readdir(assetsDir)).filter((n) => !n.startsWith("."));
const map = new Map();

// Hash binaries first, then CSS (whose content changes after rewriting font/image URLs).
const order = [...names].sort((a, b) => (extname(a) === ".css") - (extname(b) === ".css"));
for (const name of order) {
  const path = join(assetsDir, name);
  let body = await readFile(path);
  if (extname(name) === ".css" || extname(name) === ".js") {
    const text = extname(name) === ".css" ? rewrite(body.toString("utf8")) : body.toString("utf8");
    const loader = extname(name).slice(1);
    body = Buffer.from((await transform(text, { loader, minify: true })).code);
    await writeFile(path, body);
  }
  const hash = createHash("sha256").update(body).digest("hex").slice(0, 10);
  const ext = extname(name);
  const hashed = `${name.slice(0, -ext.length)}.${hash}${ext}`;
  await rename(path, join(assetsDir, hashed));
  map.set(`/assets/${name}`, `/assets/${hashed}`);
}

// The dashboard: its HTML joins the site's pages below, so its /assets/ links get hashed too.
execSync("npm run build", { cwd: app, stdio: "inherit" });
await cp(join(app, "dist", "app.html"), join(out, "app.html"));
await cp(join(app, "dist", "app-assets"), join(out, "app-assets"), { recursive: true });

// The landing pages (pages/render.mjs), then the blog's pages, the home page's post cards and the
// sitemap with both (blog/render.mjs), then llms.txt and llms-full.txt with both.
const pages = await buildPages({ root, out });
const download = await buildDownload({ out });
const posts = await buildBlog({ root, out, pages, extra: [download] });
await writeLlms({ out, pages, posts });
await writeLlmsFull({ root, out, pages, posts });

for (const entry of await readdir(out, { recursive: true, withFileTypes: true })) {
  if (!entry.isFile() || ![".html", ".xml"].includes(extname(entry.name))) continue;
  const path = join(entry.parentPath, entry.name);
  await writeFile(path, rewrite(await readFile(path, "utf8")));
}

function rewrite(text) {
  return text.replace(/\/assets\/[A-Za-z0-9._-]+/g, (ref) => map.get(ref) ?? ref);
}

console.log(`Built dist/ with ${map.size} hashed site assets, ${pages.length} landing pages, ${posts.length} blog posts and the dashboard (app.html, app-assets/).`);
