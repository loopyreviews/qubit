// usequbit.app: a static Astro site in dist/, served by server.mjs (server/worker.js holds the
// routing, headers and caching). The site's CSP allows only same-origin scripts and styles, so
// nothing is inlined, and everything Astro emits goes to /assets/ with a content hash in its name,
// which the worker caches forever.
import mdx from "@astrojs/mdx";
import { defineConfig } from "astro/config";
import dashboard from "./integrations/dashboard.mjs";

const named = (name) => name.replace(/\.astro.*$/, "").toLowerCase();

export default defineConfig({
  site: "https://usequbit.app",
  trailingSlash: "never",
  build: {
    format: "file",
    assets: "assets",
    inlineStylesheets: "never",
  },
  vite: {
    build: { assetsInlineLimit: 0 },
    environments: {
      client: {
        build: {
          rolldownOptions: {
            output: {
              // A component's script is named after it: base.<hash>.js, not Base.astro_astro_type_….
              entryFileNames: (chunk) => `assets/${named(chunk.name)}.[hash].js`,
            },
          },
        },
      },
    },
  },
  devToolbar: { enabled: false },
  // Posts keep the quotes they were written with.
  integrations: [mdx({ smartypants: false }), dashboard()],
});
