import { preload } from "react-dom";
import Base from "@/components/site/Base";
import JsonLd from "@/components/site/JsonLd";
import Compare from "@/components/site/home/Compare";
import Gallery from "@/components/site/home/Gallery";
import Hero from "@/components/site/home/Hero";
import Intro from "@/components/site/home/Intro";
import Pitch from "@/components/site/home/Pitch";
import Pricing from "@/components/site/home/Pricing";
import SelfHost from "@/components/site/home/SelfHost";
import Vault from "@/components/site/home/Vault";
import { GITHUB, ORIGIN } from "@/lib/site/config";
import { themed } from "@/lib/site/images";
import { pageMetadata } from "@/lib/site/meta";

const title = "Qubit · Kubernetes and SSH for Mac, Windows and Linux";
const summary =
  "A fast, native app for Kubernetes and SSH on Mac, Windows and Linux: every cluster resource, logs and exec, plus hosts, keys, SFTP and an end-to-end encrypted, post-quantum team vault.";

export const metadata = pageMetadata({ title, description: `${summary} Self-host the sync server or use Qubit Cloud.`, path: "/" });

export default function Home() {
  // The hero's screenshot, in the visitor's theme, before the stylesheet asks for it.
  const hero = themed("shot-overview");
  preload(hero.light.src, { as: "image", media: "(prefers-color-scheme: light)" });
  preload(hero.dark.src, { as: "image", media: "(prefers-color-scheme: dark)" });
  return (
    <>
      <JsonLd
        data={{
          "@context": "https://schema.org",
          "@graph": [
            {
              "@type": "Organization",
              "@id": `${ORIGIN}/#org`,
              name: "Qubit",
              url: `${ORIGIN}/`,
              logo: `${ORIGIN}/apple-touch-icon.png`,
              description:
                "Qubit makes a native app for Kubernetes and SSH on Mac, Windows and Linux, with an end-to-end encrypted team vault and a sync server you can host yourself.",
              sameAs: [GITHUB],
            },
            { "@type": "WebSite", "@id": `${ORIGIN}/#site`, name: "Qubit", url: `${ORIGIN}/`, publisher: { "@id": `${ORIGIN}/#org` } },
            {
              "@type": "WebPage",
              "@id": `${ORIGIN}/#page`,
              url: `${ORIGIN}/`,
              name: title,
              description: summary,
              isPartOf: { "@id": `${ORIGIN}/#site` },
              about: { "@id": `${ORIGIN}/#org` },
            },
          ],
        }}
      />
      <Base home>
        <main className="home-main">
          <Hero />
          <div className="home-rest">
            <Intro />
            <Pitch />
            <SelfHost />
            <Gallery />
            <Vault />
            <Pricing />
            <Compare />
          </div>
        </main>
      </Base>
    </>
  );
}
