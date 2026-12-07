import type { Metadata, Viewport } from "next";
import type { ReactNode } from "react";
import { Icon } from "@/components/docs/icon";
import { AppleMark, Lockup } from "@/components/docs/logo";
import { Shell } from "@/components/docs/shell";
import { getNav } from "@/lib/docs/content";
import { getSearchIndex } from "@/lib/docs/search";
import { nonce } from "@/lib/nonce";
import { NAME, SITE } from "@/lib/site";
import "@/styles/docs/index.css";

export const metadata: Metadata = {
  metadataBase: new URL(SITE),
  title: { template: `%s · ${NAME} docs`, default: `${NAME} docs` },
  applicationName: NAME,
  icons: {
    icon: [
      { url: "/icon.svg", type: "image/svg+xml" },
      { url: "/favicon-32.png", sizes: "32x32", type: "image/png" },
    ],
    apple: "/apple-touch-icon.png",
  },
};

export const viewport: Viewport = {
  themeColor: [
    { media: "(prefers-color-scheme: light)", color: "#ffffff" },
    { media: "(prefers-color-scheme: dark)", color: "#000000" },
  ],
};

export default async function DocsLayout({ children }: { children: ReactNode }) {
  await nonce();
  const [nav, index] = await Promise.all([getNav(), getSearchIndex()]);
  const shellNav = nav.map((g) => ({
    group: g.group,
    icon: <Icon name={g.icon} size={15} />,
    pages: g.pages.map((p) => ({ href: p.href, label: p.label })),
  }));
  return (
    <html lang="en">
      <body className="docs">
        <Shell nav={shellNav} lockup={<Lockup />} apple={<AppleMark />} index={index}>
          {children}
        </Shell>
      </body>
    </html>
  );
}
