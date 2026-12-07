// The home page's root layout. The site's other pages have their own, (sub), whose <body> carries
// the `sub` class (room under the always-visible header); a layout can't tell which page it holds,
// so the two are separate root layouts around one Document.
import type { ReactNode } from "react";
import Document, { siteMetadata, siteViewport } from "@/components/site/Document";

export const metadata = siteMetadata;
export const viewport = siteViewport;

export default function HomeLayout({ children }: { children: ReactNode }) {
  return <Document>{children}</Document>;
}
