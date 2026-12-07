// Inter, the site's one typeface. next/font serves it under a hashed name, preloads it on every page
// and names it in --font-inter, which --font-sans (src/styles/base.css) puts first.
import localFont from "next/font/local";

export const inter = localFont({
  src: "../../assets/inter.woff2",
  weight: "400 600",
  style: "normal",
  display: "swap",
  variable: "--font-inter",
  // The stylesheet's own fallbacks (system fonts) stand in while it loads, as before.
  adjustFontFallback: false,
});
