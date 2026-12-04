// Copies site/ to dist/, renaming every file under assets/ to name.<hash>.ext and
// rewriting references in HTML and CSS, so the Worker can cache assets/ forever.
import { createHash } from "node:crypto";
import { cp, mkdir, readdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { extname, join } from "node:path";

const root = new URL(".", import.meta.url).pathname;
const src = join(root, "site");
const out = join(root, "dist");

await rm(out, { recursive: true, force: true });
await mkdir(out, { recursive: true });
await cp(src, out, { recursive: true });

const assetsDir = join(out, "assets");
const names = (await readdir(assetsDir)).filter((n) => !n.startsWith("."));
const map = new Map();

// Hash binaries first, then CSS (whose content changes after rewriting font/image URLs).
const order = [...names].sort((a, b) => (extname(a) === ".css") - (extname(b) === ".css"));
for (const name of order) {
  const path = join(assetsDir, name);
  let body = await readFile(path);
  if (extname(name) === ".css") {
    body = Buffer.from(rewrite(body.toString("utf8")));
    await writeFile(path, body);
  }
  const hash = createHash("sha256").update(body).digest("hex").slice(0, 10);
  const ext = extname(name);
  const hashed = `${name.slice(0, -ext.length)}.${hash}${ext}`;
  await rename(path, join(assetsDir, hashed));
  map.set(`/assets/${name}`, `/assets/${hashed}`);
}

for (const name of await readdir(out)) {
  if (extname(name) !== ".html") continue;
  const path = join(out, name);
  await writeFile(path, rewrite(await readFile(path, "utf8")));
}

function rewrite(text) {
  return text.replace(/\/assets\/[A-Za-z0-9._-]+/g, (ref) => map.get(ref) ?? ref);
}

console.log(`Built dist/ with ${map.size} hashed assets.`);
