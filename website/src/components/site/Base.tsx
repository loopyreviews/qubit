// A page of the site: the icon sprite, the floating header, the page's <main> and the footer.
import type { ReactNode } from "react";
import Footer from "./Footer";
import Header from "./Header";
import Sprite from "./Sprite";

export default function Base({ home = false, children }: { home?: boolean; children: ReactNode }) {
  return (
    <>
      <Sprite home={home} />
      <Header home={home} />
      {children}
      <Footer home={home} />
    </>
  );
}
