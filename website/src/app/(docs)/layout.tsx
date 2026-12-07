import type { ReactNode } from "react";
import { nonce } from "@/lib/nonce";

export default async function DocsLayout({ children }: { children: ReactNode }) {
  await nonce();
  return (
    <html lang="en">
      <body>{children}</body>
    </html>
  );
}
