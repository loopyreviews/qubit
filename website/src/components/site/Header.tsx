// The floating bar, shown on every page from the start. Signed in, Sign in becomes Dashboard and the account's picture
// opens the account menu (HeaderScript).
import { DOCS, DOWNLOAD } from "@/lib/site/config";
import Brand from "./Brand";
import HeaderScript from "./HeaderScript";
import Icon from "./Icon";

export default function Header({ home = false }: { home?: boolean }) {
  return (
    <>
      <header className="top shown" id="top">
        <Brand />
        <nav className="nav" aria-label="Links">
          <a className="ext" href={DOCS}>
            Docs
            <Icon name="arrow" />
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
