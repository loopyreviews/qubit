// npm run dev: the mock API (behind the Worker's proxy code) plus Vite with /api proxied to it.
// Sign in as ada@acme.dev (or grace@acme.dev for the two-factor step, code 123456, or
// sam@example.com for no organizations) with the password "correct horse battery staple".
import { createServer } from "vite";
import { startMock } from "./server.mjs";

await startMock({ upstream: false });
const vite = await createServer({ configFile: new URL("../dashboard/vite.config.ts", import.meta.url).pathname });
await vite.listen();
vite.printUrls();
