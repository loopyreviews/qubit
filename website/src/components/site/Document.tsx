// <html> and <body> for the marketing site, with its stylesheet and font. The head's title,
// description and social cards come from each page's metadata (src/lib/site/meta.ts).
import type { Metadata, Viewport } from "next";
import type { ReactNode } from "react";
import { nonce } from "@/lib/nonce";
import { ORIGIN } from "@/lib/site/config";
import "@/styles/index.css";
import { inter } from "./font";

export const siteMetadata: Metadata = {
  metadataBase: new URL(ORIGIN),
  icons: {
    icon: [
      { url: "/favicon.ico", sizes: "32x32" },
      { url: "/icon.svg", type: "image/svg+xml" },
      { url: "/favicon-32.png", type: "image/png", sizes: "32x32" },
    ],
    apple: "/apple-touch-icon.png",
  },
};

export const siteViewport: Viewport = {
  width: "device-width",
  initialScale: 1,
  colorScheme: "light dark",
  themeColor: [
    { media: "(prefers-color-scheme: light)", color: "#ffffff" },
    { media: "(prefers-color-scheme: dark)", color: "#000000" },
  ],
};

export default async function Document({ bodyClass, children }: { bodyClass?: string; children: ReactNode }) {
  // Renders every page per request, so Next can put the request's CSP nonce on its scripts.
  await nonce();
  return (
    // FooterScript adds the `js` class once it runs.
    <html lang="en" className={inter.variable} suppressHydrationWarning>
      <body className={bodyClass}>{children}</body>
    </html>
  );
}
