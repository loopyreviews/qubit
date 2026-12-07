import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";

// A standalone build of the dashboard (dist/app.html + dist/app-assets/) for the self-hosted server,
// which embeds it. The site itself mounts the dashboard through Next (src/app/(dashboard)).
// In dev, /api goes to the mock server (mock/dev.mjs).
const MOCK_PORT = Number(process.env.MOCK_PORT ?? 8788);

// The same SPA routes the site rewrites to the dashboard (src/proxy.ts APP_ROUTES).
const APP_ROUTES = /^\/(setup|admin|signin(\/magic)?|account|orgs(\/[A-Za-z0-9-]{1,64}(\/(members|billing|audit))?)?)\/?$/;

const spaRoutes: Plugin = {
  name: "qubit-spa-routes",
  configureServer(server) {
    server.middlewares.use((req, _res, next) => {
      const path = (req.url ?? "/").split("?")[0];
      if (APP_ROUTES.test(path) || path === "/") {
        req.url = "/app.html" + (req.url?.slice(path.length) ?? "");
      }
      next();
    });
  },
};

export default defineConfig({
  root: fileURLToPath(new URL(".", import.meta.url)),
  plugins: [react(), spaRoutes],
  // The site's favicons, at the root as in production (dev only: copyPublicDir is off).
  publicDir: "../public",
  build: {
    outDir: "../dist",
    emptyOutDir: true,
    assetsDir: "app-assets",
    copyPublicDir: false,
    rollupOptions: { input: fileURLToPath(new URL("app.html", import.meta.url)) },
  },
  worker: { format: "es" },
  server: {
    port: Number(process.env.PORT ?? 5173),
    strictPort: true,
    proxy: { "/api": { target: `http://127.0.0.1:${MOCK_PORT}`, changeOrigin: false } },
  },
});
