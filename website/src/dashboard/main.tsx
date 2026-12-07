// Entry for the standalone Vite build (npm run build:dashboard), which the self-hosted server
// embeds. The site mounts root.tsx through Next instead (src/app/(dashboard)).
import { createRoot } from "react-dom/client";
import DashboardRoot from "./root.tsx";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/components.css";
import "./styles/shell.css";
import "./styles/pages.css";
import "./styles/setup.css";

createRoot(document.getElementById("root")!).render(<DashboardRoot />);
