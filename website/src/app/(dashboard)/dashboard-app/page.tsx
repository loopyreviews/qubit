import { Mount } from "./mount";

// Every dashboard path (src/proxy.ts APP_ROUTES) is rewritten here; the SPA's own router reads
// the browser's URL, so /account, /orgs/x/members etc. all render from this one page.
export default function DashboardPage() {
  return <Mount />;
}
