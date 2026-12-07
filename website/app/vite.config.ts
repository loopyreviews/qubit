import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin } from "vite";

// The dashboard builds to dist/app.html + dist/app-assets/ (hashed, cached forever by the Worker);
// the site's build (website/integrations/dashboard.mjs) copies both in beside the marketing site.
// In dev, /api goes to the mock server (mock/dev.mjs), which runs the Worker's own proxy code in
// front of fixture data.
const MOCK_PORT = Number(process.env.MOCK_PORT ?? 8788);

// The same SPA routes the Worker answers with the app's HTML (server/worker.js APP_ROUTES).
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
  plugins: [react(), spaRoutes],
  // The site's favicons, at the root as in production (dev only: copyPublicDir is off).
  publicDir: "../public",
  build: {
    outDir: "dist",
    emptyOutDir: true,
    assetsDir: "app-assets",
    copyPublicDir: false,
    rollupOptions: { input: "app.html" },
  },
  worker: { format: "es" },
  server: {
    port: Number(process.env.PORT ?? 5173),
    strictPort: true,
    proxy: { "/api": { target: `http://127.0.0.1:${MOCK_PORT}`, changeOrigin: false } },
  },
});
