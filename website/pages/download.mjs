// The download page (dist/download.html): a platform picker, one Download button and three install
// steps for the chosen platform, then every build and a few links. assets/download.js picks the
// visitor's platform and, when the page is opened as /download?auto (the site's Download buttons),
// starts that download. Without JavaScript it is macOS's steps and the full list of links.
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { chrome, esc, head, trimSprite } from "../blog/render.mjs";

const BASE = "https://downloads.usequbit.app/latest";
const DOCS = "https://docs.usequbit.app";

/** Every build, in picker order. `steps` names the set of install steps it shows. */
export const DOWNLOADS = [
  { id: "mac", os: "macOS", detail: "Apple silicon", arch: "Apple silicon", type: "DMG", logo: "i-apple", file: "Qubit-macOS-arm64.dmg", steps: "mac", req: "macOS 13 or later" },
  { id: "windows", os: "Windows", detail: "x64", arch: "x64", type: "EXE", logo: "i-windows", file: "Qubit-windows-x64-setup.exe", steps: "windows", req: "Windows 10 or 11" },
  { id: "deb", os: "Ubuntu, Debian", detail: "x86_64", arch: "x86_64", type: "DEB", logo: "i-ubuntu", file: "qubit_amd64.deb", steps: "deb", req: "Ubuntu 22.04, Debian 12 or later" },
  { id: "appimage", os: "Linux", detail: "AppImage, x86_64", arch: "x86_64", type: "AppImage", logo: "i-linux", file: "Qubit-linux-x86_64.AppImage", steps: "appimage", req: "Ubuntu 22.04, Fedora 36 or later" },
  { id: "deb-arm64", os: "Ubuntu, Debian", detail: "ARM64", arch: "ARM64", type: "DEB", logo: "i-ubuntu", file: "qubit_arm64.deb", steps: "deb", req: "Ubuntu 22.04, Debian 12 or later" },
  { id: "appimage-arm64", os: "Linux", detail: "AppImage, ARM64", arch: "ARM64", type: "AppImage", logo: "i-linux", file: "Qubit-linux-aarch64.AppImage", steps: "appimage", req: "Ubuntu 22.04, Fedora 36 or later" },
];

const url = (d) => `${BASE}/${d.file}`;
const icon = (id, cls = "ico") => `<svg class="${cls}" aria-hidden="true"><use href="#${id}"/></svg>`;
const appIcon = (cls = "ill-app") => `<img class="${cls}" src="/assets/icon.svg" width="64" height="64" alt="">`;

// ------------------------------------------------------------------------------- Illustrations

/** A file in a Downloads stack, its type on a band. */
function fileIll(type, name) {
  return `<div class="ill ill-file">
      <span class="ill-tip">Downloads</span>
      <span class="ill-doc"><span class="ill-band">${esc(type)}</span></span>
      <span class="ill-name dl-file">${esc(name)}</span>
    </div>`;
}

const cursor = `<svg class="ill-cursor" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 3.5v15.2l4.1-3.9 2.6 6 2.7-1.2-2.6-5.9h5.7z"/></svg>`;

function terminalIll(title, lines) {
  return `<div class="ill ill-term">
      <div class="ill-term-win">
        <div class="ill-bar"><i></i><i></i><i></i><span>${esc(title)}</span></div>
        <pre>${lines.join("\n")}</pre>
      </div>
    </div>`;
}

const STEPS = {
  mac: [
    [fileIll("DMG", "Qubit-macOS-arm64.dmg"), "Open the <b>.dmg</b> from <b>Downloads</b>"],
    [
      `<div class="ill ill-drag">
      <span class="ill-drag-app">${appIcon()}${cursor}<span>Qubit</span></span>
      <svg class="ill-dash" viewBox="0 0 120 40" aria-hidden="true"><path d="M6 30C40 4 80 4 112 26"/><path d="m104 16 8 10-12 3"/></svg>
      <span class="ill-folder"><svg viewBox="0 0 80 64" aria-hidden="true"><path class="f-back" d="M4 10a6 6 0 0 1 6-6h18l7 7h35a6 6 0 0 1 6 6v6H4z"/><path class="f-front" d="M4 18h72v36a6 6 0 0 1-6 6H10a6 6 0 0 1-6-6z"/><path class="f-glyph" d="M40 28 31 48M40 28l9 20M33.5 42h13"/></svg><span>Applications</span></span>
    </div>`,
      "Drag <b>Qubit</b> into <b>Applications</b>",
    ],
    [
      `<div class="ill ill-finder">
      <div class="ill-win">
        <div class="ill-bar"><i></i><i></i><i></i><span>Applications</span></div>
        <ul>
          <li><span class="ill-dot"></span>Mail</li>
          <li><span class="ill-dot"></span>Notes</li>
          <li><span class="ill-dot"></span>Preview</li>
          <li class="on">${appIcon("ill-mini")}Qubit</li>
          <li><span class="ill-dot"></span>Safari</li>
          <li><span class="ill-dot"></span>Terminal</li>
        </ul>
      </div>
    </div>`,
      "Open <b>Qubit</b> from <b>Applications</b>",
    ],
  ],
  windows: [
    [fileIll("EXE", "Qubit-windows-x64-setup.exe"), "Run the <b>setup</b> from <b>Downloads</b>"],
    [
      `<div class="ill ill-setup">
      <div class="ill-win">
        <div class="ill-bar ill-bar-win"><span>Qubit Setup</span><i></i><i></i><i></i></div>
        <div class="ill-setup-body">
          ${appIcon()}
          <span class="ill-setup-copy"><b>Installing</b><span class="ill-progress"><span></span></span></span>
        </div>
      </div>
    </div>`,
      "Installs for you, <b>no admin</b>",
    ],
    [
      `<div class="ill ill-start">
      <div class="ill-start-panel">
        <span class="ill-search"><svg class="ico ico-line" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="6"/><path d="m20 20-4.5-4.5"/></svg>Qubit</span>
        <span class="ill-result">${appIcon("ill-mini")}<span><b>Qubit</b><small>App</small></span></span>
      </div>
      <span class="ill-taskbar">${icon("i-windows", "ill-win-logo")}</span>
    </div>`,
      "Open <b>Qubit</b> from <b>Start</b>",
    ],
  ],
  deb: [
    [fileIll("DEB", "qubit_amd64.deb"), "Download the <b>.deb</b>"],
    [
      terminalIll("~/Downloads", [
        `<span class="t-p">$</span> sudo apt install ./<span class="dl-file">qubit_amd64.deb</span>`,
        `<span class="t-m">Setting up qubit …</span>`,
        `<span class="t-p">$</span> <span class="t-caret"></span>`,
      ]),
      "Install it with <b>apt</b>",
    ],
    [
      `<div class="ill ill-grid">
      <span class="ill-tile"></span><span class="ill-tile"></span><span class="ill-tile"></span>
      <span class="ill-tile"></span><span class="ill-tile on">${appIcon()}</span><span class="ill-tile"></span>
      <span class="ill-grid-label">Qubit</span>
    </div>`,
      "Open <b>Qubit</b> from your apps",
    ],
  ],
  appimage: [
    [fileIll("AppImage", "Qubit-linux-x86_64.AppImage"), "Download the <b>AppImage</b>"],
    [
      terminalIll("~/Downloads", [
        `<span class="t-p">$</span> chmod +x <span class="dl-file">Qubit-linux-x86_64.AppImage</span>`,
        `<span class="t-p">$</span> ./<span class="dl-file">Qubit-linux-x86_64.AppImage</span>`,
      ]),
      "Make it <b>executable</b> and run it",
    ],
    [
      `<div class="ill ill-app-win">
      <div class="ill-win">
        <div class="ill-bar ill-bar-win"><span>Qubit</span><i></i><i></i><i></i></div>
        <div class="ill-app-body">
          <span class="ill-side"><i></i><i></i><i></i><i></i></span>
          <span class="ill-main"><svg class="ill-mark" aria-hidden="true"><use href="#mark"/></svg></span>
        </div>
      </div>
    </div>`,
      "<b>Qubit</b> opens",
    ],
  ],
};

function steps(kind, active) {
  const cards = STEPS[kind]
    .map(([ill, caption], i) => `<li class="dl-step"><div class="dl-card">${ill}</div><p><span class="dl-num">${i + 1}</span>${caption}</p></li>`)
    .join("\n      ");
  return `<ol class="dl-steps" data-steps="${kind}"${active ? "" : " hidden"} aria-label="Install steps">
      ${cards}
    </ol>`;
}

function option(d, selected) {
  return `<li class="dl-opt" role="option" id="opt-${d.id}" aria-selected="${selected}" data-id="${d.id}" data-url="${url(d)}" data-file="${d.file}" data-steps="${d.steps}" data-req="${esc(d.req)}" data-logo="${d.logo}" data-os="${esc(d.os)}" data-detail="${esc(d.detail)}">
          ${icon(d.logo, "dl-logo")}<span class="dl-opt-os">${esc(d.os)}</span><span class="dl-opt-detail">${esc(d.detail)}</span>${icon("i-check", "ico ico-line dl-tick")}
        </li>`;
}

function row(d) {
  return `<li><a class="dl-row" href="${url(d)}" data-id="${d.id}">
        ${icon(d.logo, "dl-logo")}
        <span class="dl-row-name"><b>${esc(d.os)}</b><span>${esc(d.arch)}</span></span>
        <span class="dl-type">${esc(d.type)}</span>
        <span class="dl-row-go">${icon("i-down", "ico ico-line")}</span>
      </a></li>`;
}

function body() {
  const mac = DOWNLOADS[0];
  return `<main class="dl">
  <section class="tile dl-hero" aria-labelledby="dl-title">
    <div class="dl-intro">
    <h1 id="dl-title" data-auto="You’re almost there.">Download Qubit</h1>
    <p class="dl-line" id="dl-line" hidden>Your download will begin automatically. If it didn’t, <a id="dl-manual" href="${url(mac)}">download Qubit manually</a>.</p>

    <div class="dl-pick">
      <button class="dl-picker" id="dl-picker" type="button" aria-haspopup="listbox" aria-expanded="false" aria-controls="dl-list" aria-label="Platform">
        <span id="dl-picked">${icon(mac.logo, "dl-logo")}<span class="dl-opt-os">${esc(mac.os)}</span><span class="dl-opt-detail">${esc(mac.detail)}</span></span>
        ${icon("i-chev", "ico ico-line dl-chev")}
      </button>
      <ul class="dl-list" id="dl-list" role="listbox" aria-label="Platform" tabindex="-1" hidden>
        ${DOWNLOADS.map((d, i) => option(d, i === 0)).join("\n        ")}
      </ul>
    </div>

    <a class="btn btn-mac dl-go" id="dl-go" href="${url(mac)}">Download${icon("i-down", "ico ico-line ico-down")}</a>
    <p class="dl-req" id="dl-req">${esc(mac.req)}</p>
    </div>

    ${Object.keys(STEPS).map((k) => steps(k, k === "mac")).join("\n    ")}
  </section>

  <section class="tile dl-all" aria-labelledby="dl-all-title">
    <h2 class="title" id="dl-all-title">All downloads</h2>
    <ul class="dl-rows">
      ${DOWNLOADS.map(row).join("\n      ")}
    </ul>
  </section>

  <section class="tile prose dl-about" aria-labelledby="dl-about-title">
    <h2 class="title" id="dl-about-title">What you’re installing</h2>
    <p>Qubit is one native app for Kubernetes clusters, SSH hosts and terminals. It reads every cluster in your kubeconfig, keeps your hosts and keys in an end-to-end encrypted vault you can share with your team, and opens a shell on a server or inside a pod without leaving the app.</p>
    <p>On a Mac, Qubit keeps itself up to date. It checks for a new release when it starts and every four hours, downloads it in the background, and installs it when you restart or quit, and only if the build passes Gatekeeper and carries our Apple Developer ID.</p>
    <p>Qubit’s source is on <a href="https://github.com/loopyreviews/qubit">GitHub</a>, and the <a href="${DOCS}/quickstart">quickstart</a> walks through connecting your first cluster and host.</p>
  </section>

  <section class="tile dl-while" aria-labelledby="dl-while-title">
    <h2 class="dl-while-title" id="dl-while-title">While Qubit installs</h2>
    <ul class="dl-links">
      <li><a class="dl-link" href="${DOCS}/quickstart">${icon("i-rocket", "ico ico-line")}${icon("i-arrow", "ico ico-line dl-ext")}<span>Quickstart</span></a></li>
      <li><a class="dl-link" href="${DOCS}">${icon("i-file-code", "ico ico-line")}${icon("i-arrow", "ico ico-line dl-ext")}<span>Docs</span></a></li>
      <li><a class="dl-link" href="https://github.com/loopyreviews/qubit">${icon("i-github")}${icon("i-arrow", "ico ico-line dl-ext")}<span>GitHub</span></a></li>
    </ul>
  </section>
</main>`;
}

/** Writes dist/download.html with the home page's head, sprite, header and footer. */
export async function buildDownload({ out }) {
  const { sprite, header, tail } = chrome(await readFile(join(out, "index.html"), "utf8"));
  const html = `${head({
    title: "Download · Qubit",
    description: "Download Qubit for macOS, Windows and Linux: Kubernetes and SSH in one native app.",
    path: "/download",
    image: "/assets/og.jpg",
    imageAlt: "Qubit's cluster overview on a pastel blue gradient.",
    type: "website",
    // A WebPage, not a SoftwareApplication: Google requires ratings or reviews on that type, and Qubit
    // has none to give.
    jsonld: {
      "@context": "https://schema.org",
      "@type": "WebPage",
      name: "Download Qubit",
      description: "Download Qubit for macOS, Windows and Linux: Kubernetes and SSH in one native app.",
      url: "https://usequbit.app/download",
    },
  })}
${sprite}

${header}

${body()}

${tail.replace('<script src="/assets/site.js" defer></script>', '<script src="/assets/site.js" defer></script>\n<script src="/assets/download.js" defer></script>')}`;
  await writeFile(join(out, "download.html"), trimSprite(html));
  return { path: "/download" };
}
