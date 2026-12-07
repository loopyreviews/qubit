// The floating bar. On the home page it drops in once the hero is scrolled past; on every other
// page it shows from the start. Signed in, Sign in becomes Dashboard and the account's picture
// opens the account menu (HeaderScript).
import { DOCS, DOWNLOAD } from "@/lib/site/config";
import Brand from "./Brand";
import HeaderScript from "./HeaderScript";

export default function Header({ home = false }: { home?: boolean }) {
  return (
    <>
      <header className={home ? "top" : "top shown"} id="top">
        <Brand />
        <nav className="nav" aria-label="Links">
          <a className="ext" href={DOCS}>
            Docs
          </a>
          <a href={home ? "#pricing" : "/#pricing"}>Pricing</a>
          <a href={DOWNLOAD}>Download</a>
          <a className="btn btn-sm btn-mac nav-cta" href="/signin" data-signed-in-href="/orgs" data-signed-in-label="Dashboard">
            Sign in
          </a>
          <button className="nav-avatar" type="button" aria-label="Account" aria-haspopup="menu" aria-expanded="false" hidden>
            <span className="avatar"></span>
          </button>
        </nav>
      </header>
      <HeaderScript />
    </>
  );
}
