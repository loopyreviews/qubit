// The 404 page for a URL no route matches, in the marketing site's look. Next renders it outside
// every layout, so it brings the site's stylesheet and font itself (through Document's module).
import type { Metadata } from "next";
import { siteMetadata, siteViewport } from "@/components/site/Document";
import { inter } from "@/components/site/font";
import NotFound from "@/components/site/NotFound";
import { nonce } from "@/lib/nonce";

export const metadata: Metadata = {
  ...siteMetadata,
  title: "Page not found · Qubit",
  description: "This page doesn't exist.",
  robots: { index: false },
  alternates: { types: { "application/rss+xml": [{ url: "/blog/feed.xml", title: "Qubit blog" }] } },
};
export const viewport = siteViewport;

export default async function GlobalNotFound() {
  // Per request, so Next's scripts carry the CSP nonce.
  await nonce();
  return (
    <html lang="en" className={inter.variable}>
      <body>
        <NotFound />
      </body>
    </html>
  );
}
