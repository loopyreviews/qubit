// A page of the site: the icon sprite (plus any `icons` the page needs beyond the usual set), the floating header, the page's <main> and the footer.
import type { ReactNode } from "react";
import Footer from "./Footer";
import Header from "./Header";
import Sprite from "./Sprite";

export default function Base({
  home = false,
  icons,
  children,
}: {
  home?: boolean;
  icons?: string[];
  children: ReactNode;
}) {
  return (
    <>
      <Sprite home={home} extra={icons} />
      <Header home={home} />
      {children}
      <Footer home={home} />
    </>
  );
}
