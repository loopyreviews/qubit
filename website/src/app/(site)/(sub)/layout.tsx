// Every page of the site but home: the header shows from the start, and <body class="sub"> leaves
// room under it. See (home)/layout.tsx.
import type { ReactNode } from "react";
import Document, { siteMetadata, siteViewport } from "@/components/site/Document";

export const metadata = siteMetadata;
export const viewport = siteViewport;

export default function SubLayout({ children }: { children: ReactNode }) {
  return <Document bodyClass="sub">{children}</Document>;
}
