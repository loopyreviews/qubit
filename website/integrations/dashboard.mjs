// Builds the dashboard (app/, Vite) after the site and copies it in beside it: dist/app.html, which
// server/worker.js serves for the dashboard's routes, and dist/app-assets/ (hashed by Vite).
import { execSync } from "node:child_process";
import { existsSync } from "node:fs";
import { cp } from "node:fs/promises";
import { fileURLToPath } from "node:url";

export default function dashboard() {
  return {
    name: "qubit-dashboard",
    hooks: {
      "astro:build:done": async ({ dir, logger }) => {
        if (process.env.QUBIT_SKIP_DASHBOARD) {
          logger.warn("QUBIT_SKIP_DASHBOARD is set: dist/ has no dashboard.");
          return;
        }
        const app = fileURLToPath(new URL("../app/", import.meta.url));
        if (!existsSync(`${app}node_modules`)) execSync("npm ci", { cwd: app, stdio: "inherit" });
        execSync("npm run build", { cwd: app, stdio: "inherit" });
        const out = fileURLToPath(dir);
        await cp(`${app}dist/app.html`, `${out}app.html`);
        await cp(`${app}dist/app-assets`, `${out}app-assets`, { recursive: true });
        logger.info("Copied the dashboard into dist/ (app.html, app-assets/).");
      },
    },
  };
}
