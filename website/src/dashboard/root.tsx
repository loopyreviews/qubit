import { StrictMode } from "react";
import { App } from "./app.tsx";
import { ToastProvider } from "./components/overlay.tsx";
import { applyStoredTheme } from "./lib/theme.ts";
import { SessionProvider } from "./session.tsx";

applyStoredTheme();

export default function DashboardRoot() {
  return (
    <StrictMode>
      <SessionProvider>
        <ToastProvider>
          <App />
        </ToastProvider>
      </SessionProvider>
    </StrictMode>
  );
}
