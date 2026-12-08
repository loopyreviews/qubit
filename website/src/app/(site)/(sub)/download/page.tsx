// A platform picker, one Download button and three install steps for the chosen platform, then
// every build and a few links. DownloadScript picks the visitor's platform and, opened as
// /download?auto (the site's Download buttons), starts that download. Without JavaScript it is
// macOS's steps and the full list of links.
import Base from "@/components/site/Base";
import Icon from "@/components/site/Icon";
import JsonLd from "@/components/site/JsonLd";
import DownloadScript from "@/components/site/download/DownloadScript";
import InstallSteps from "@/components/site/download/InstallSteps";
import Picker from "@/components/site/download/Picker";
import { DOCS, GITHUB } from "@/lib/site/config";
import { BUILDS, STEPS_KINDS, buildUrl } from "@/lib/site/downloads";
import { pageMetadata } from "@/lib/site/meta";

export const metadata = pageMetadata({
  title: "Download · Qubit",
  description: "Download Qubit for macOS, Windows and Linux: Kubernetes and SSH in one native app.",
  path: "/download",
});

const links = [
  { label: "Quickstart", href: `${DOCS}/quickstart`, icon: "rocket", solid: false },
  { label: "Docs", href: DOCS, icon: "file-code", solid: false },
  { label: "GitHub", href: GITHUB, icon: "github", solid: true },
];

// The icons this page uses beyond the usual set: each build's platform logo, the windows mark in the
// install steps, and the links under the picker.
const icons = [...BUILDS.map((b) => b.logo), "windows", ...links.map((l) => l.icon)].map((n) => `i-${n}`);

export default function Download() {
  const mac = BUILDS[0];
  return (
    <>
      {/* A WebPage, not a SoftwareApplication: Google requires ratings or reviews on that type, and
          Qubit has none to give. */}
      <JsonLd
        data={{
          "@context": "https://schema.org",
          "@type": "WebPage",
          name: "Download Qubit",
          description: "Download Qubit for macOS, Windows and Linux: Kubernetes and SSH in one native app.",
          url: "https://usequbit.app/download",
        }}
      />
      <Base icons={icons}>
        <main className="dl">
          <section className="tile dl-hero" aria-labelledby="dl-title">
            <div className="dl-intro">
              <h1 id="dl-title" data-auto="You’re almost there.">
                Download Qubit
              </h1>
              <p className="dl-line" id="dl-line" hidden>
                Your download will begin automatically. If it didn’t,{" "}
                <a id="dl-manual" href={buildUrl(mac)}>
                  download Qubit manually
                </a>
                .
              </p>
              <Picker />
              <a className="btn btn-mac dl-go" id="dl-go" href={buildUrl(mac)}>
                Download
                <Icon name="down" className="ico-down" />
              </a>
              <p className="dl-req" id="dl-req">
                {mac.req}
              </p>
            </div>
            {STEPS_KINDS.map((kind) => (
              <InstallSteps kind={kind} active={kind === "mac"} key={kind} />
            ))}
          </section>

          <section className="tile dl-all" aria-labelledby="dl-all-title">
            <h2 className="title" id="dl-all-title">
              All downloads
            </h2>
            <ul className="dl-rows">
              {BUILDS.map((b) => (
                <li key={b.id}>
                  <a className="dl-row" href={buildUrl(b)} data-id={b.id}>
                    <Icon name={b.logo} kind="bare" className="dl-logo" />
                    <span className="dl-row-name">
                      <b>{b.os}</b>
                      <span>{b.arch}</span>
                    </span>
                    <span className="dl-type">{b.type}</span>
                    <span className="dl-row-go">
                      <Icon name="down" />
                    </span>
                  </a>
                </li>
              ))}
            </ul>
          </section>

          <section className="tile prose dl-about" aria-labelledby="dl-about-title">
            <h2 className="title" id="dl-about-title">
              What you’re installing
            </h2>
            <p>
              Qubit is one native app for Kubernetes clusters, SSH hosts and terminals. It reads every cluster in your
              kubeconfig, keeps your hosts and keys in an end-to-end encrypted vault you can share with your team, and
              opens a shell on a server or inside a pod without leaving the app.
            </p>
            <p>
              On a Mac, Qubit keeps itself up to date. It checks for a new release when it starts and every four hours,
              downloads it in the background, and installs it when you restart or quit, and only if the build passes
              Gatekeeper and carries our Apple Developer ID.
            </p>
            <p>
              Qubit’s source is on <a href={GITHUB}>GitHub</a>, and the <a href={`${DOCS}/quickstart`}>quickstart</a>{" "}
              walks through connecting your first cluster and host.
            </p>
          </section>

          <section className="tile dl-while" aria-labelledby="dl-while-title">
            <h2 className="dl-while-title" id="dl-while-title">
              While Qubit installs
            </h2>
            <ul className="dl-links">
              {links.map((l) => (
                <li key={l.label}>
                  <a className="dl-link" href={l.href}>
                    <Icon name={l.icon} kind={l.solid ? "solid" : "line"} />
                    <Icon name="arrow" className="dl-ext" />
                    <span>{l.label}</span>
                  </a>
                </li>
              ))}
            </ul>
          </section>
          <DownloadScript />
        </main>
      </Base>
    </>
  );
}
