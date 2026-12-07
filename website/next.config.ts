import createMDX from "@next/mdx";
import type { NextConfig } from "next";

// Headers every response carries. The Content-Security-Policy is per request (a nonce), so it is
// set in src/proxy.ts instead.
const SECURITY_HEADERS = [
  { key: "Strict-Transport-Security", value: "max-age=31536000" },
  { key: "X-Content-Type-Options", value: "nosniff" },
  { key: "Referrer-Policy", value: "strict-origin-when-cross-origin" },
  { key: "X-Frame-Options", value: "DENY" },
  { key: "Cross-Origin-Opener-Policy", value: "same-origin" },
  { key: "Permissions-Policy", value: "camera=(), microphone=(), geolocation=(), payment=(), usb=()" },
];

const config: NextConfig = {
  output: "standalone",
  poweredByHeader: false,
  reactStrictMode: true,
  experimental: { globalNotFound: true, agentUpgrade: false },
  agentRules: false,
  pageExtensions: ["ts", "tsx", "mdx"],
  // MDX sources are read at request time for the Markdown copies and llms.txt.
  outputFileTracingIncludes: { "/**": ["./src/content/**/*"] },
  async headers() {
    return [{ source: "/:path*", headers: SECURITY_HEADERS }];
  },
};

const withMDX = createMDX({
  options: {
    remarkPlugins: ["remark-frontmatter", "remark-mdx-frontmatter", "remark-gfm"],
    rehypePlugins: ["rehype-slug"],
  },
});

export default withMDX(config);
