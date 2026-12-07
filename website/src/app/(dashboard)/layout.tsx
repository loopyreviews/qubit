import type { Metadata, Viewport } from "next";
import { headers } from "next/headers";
import type { ReactNode } from "react";
import "@/dashboard/styles/tokens.css";
import "@/dashboard/styles/base.css";
import "@/dashboard/styles/components.css";
import "@/dashboard/styles/shell.css";
import "@/dashboard/styles/pages.css";
import "@/dashboard/styles/setup.css";

export const metadata: Metadata = {
  title: "Qubit",
  robots: { index: false, follow: false },
  icons: {
    icon: [
      { url: "/favicon.ico", sizes: "32x32" },
      { url: "/icon.svg", type: "image/svg+xml" },
    ],
    apple: "/apple-touch-icon.png",
  },
};

export const viewport: Viewport = {
  width: "device-width",
  initialScale: 1,
  viewportFit: "cover",
  colorScheme: "light dark",
  themeColor: [
    { media: "(prefers-color-scheme: light)", color: "#ffffff" },
    { media: "(prefers-color-scheme: dark)", color: "#0c0c0d" },
  ],
};

// The dashboard: one client-rendered SPA. Reading headers() renders it per request, which Next
// needs to put the request's CSP nonce on its scripts.
export default async function DashboardLayout({ children }: { children: ReactNode }) {
  await headers();
  return (
    <html lang="en" suppressHydrationWarning>
      <body data-app="dashboard">{children}</body>
    </html>
  );
}
