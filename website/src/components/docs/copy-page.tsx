"use client";

import { CopyButton } from "./copy-button";

/** Copies the page as Markdown: the same copy agents get with Accept: text/markdown. */
export function CopyPage({ href }: { href: string }) {
  return (
    <CopyButton
      className="copy-page"
      label="Copy page"
      text={async () => {
        const res = await fetch(href, { headers: { Accept: "text/markdown" } });
        if (!res.ok) throw new Error(String(res.status));
        return res.text();
      }}
    />
  );
}
