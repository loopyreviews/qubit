"use client";

import dynamic from "next/dynamic";

// The SPA reads window, localStorage and the URL at import time, so it never renders on the server.
const Dashboard = dynamic(() => import("@/dashboard/root.tsx"), { ssr: false });

export function Mount() {
  return <Dashboard />;
}
