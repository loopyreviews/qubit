// Landing pages: renders pages/<slug>.html (article bodies) into dist/<slug>.html, in the blog's
// look and the home page's chrome, each with its questions as an FAQ and as FAQPage JSON-LD.
// Also writes llms.txt, the site's map for AI assistants, from the pages and the blog's posts.
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { chrome, cta, card, esc, head, ORIGIN, picture } from "../blog/render.mjs";

const DOWNLOAD = "https://downloads.tryloopy.app/desktop/qubit/latest/Qubit-macOS-arm64.dmg";
const DOCS = "https://docs.usequbit.app";

// The app itself, as every page describes it to search engines.
const SOFTWARE = {
  "@type": "SoftwareApplication",
  name: "Qubit",
  url: `${ORIGIN}/`,
  applicationCategory: "DeveloperApplication",
  operatingSystem: "macOS 13 or later, Apple silicon",
  downloadUrl: DOWNLOAD,
  offers: [
    { "@type": "Offer", name: "Free", price: "0", priceCurrency: "USD" },
    { "@type": "Offer", name: "Business", price: "60", priceCurrency: "USD", description: "Per organization, per month, on Qubit Cloud" },
  ],
};

function faq(page) {
  const items = page.faq.map((item) => `<h3>${esc(item.q)}</h3>\n<p>${esc(item.a)}</p>`).join("\n");
  return `<h2 id="questions">Questions</h2>\n${items}`;
}

function jsonld(page, path) {
  return {
    "@context": "https://schema.org",
    "@graph": [
      { "@type": "WebPage", "@id": `${ORIGIN}${path}`, url: `${ORIGIN}${path}`, name: page.headline, description: page.description, about: SOFTWARE },
      {
        "@type": "FAQPage",
        mainEntity: page.faq.map((item) => ({ "@type": "Question", name: item.q, acceptedAnswer: { "@type": "Answer", text: item.a } })),
      },
    ],
  };
}

/** Renders every landing page into dist/. Returns them, each with its path, for the sitemap. */
export async function buildPages({ root, out }) {
  const pages = JSON.parse(await readFile(join(root, "pages", "pages.json"), "utf8"));
  const posts = JSON.parse(await readFile(join(root, "blog", "posts.json"), "utf8"));
  const { sprite, header, tail } = chrome(await readFile(join(out, "index.html"), "utf8"));

  for (const page of pages) {
    page.path = `/${page.slug}`;
    const body = await readFile(join(root, "pages", `${page.slug}.html`), "utf8");
    const html = `${head({
      title: `${page.title} · Qubit`,
      description: page.description,
      path: page.path,
      image: "/assets/og.jpg",
      imageAlt: "Qubit's cluster overview on a pastel blue gradient.",
      type: "website",
      jsonld: jsonld(page, page.path),
    })}
${sprite}

${header}

<main>
  <section class="post-hero" aria-labelledby="page-title">
    <div class="tile post-hero-copy">
      <a class="crumb" href="/"><svg class="ico ico-line" aria-hidden="true"><use href="#i-chev"/></svg>Qubit</a>
      <h1 id="page-title">${esc(page.headline)}</h1>
      <p class="lede">${esc(page.description)}</p>
    </div>
    <div class="tile cover cover-hero pearl g-${page.gradient}">${picture(page.cover, page.coverAlt, { cls: "rise", lazy: false })}</div>
  </section>

  <article class="tile prose">
${body}
${faq(page)}
  </article>

  ${cta()}

  <section class="tile more" aria-labelledby="more-title">
    <h2 class="title" id="more-title">Compare Qubit</h2>
    <div class="post-grid">
${posts.map((p) => card(p)).join("\n")}
    </div>
  </section>
</main>

${tail}`;
    await writeFile(join(out, `${page.slug}.html`), html);
  }

  return pages;
}

/** llms.txt (llmstxt.org): what Qubit is, and every page worth reading, in plain Markdown. */
export async function writeLlms({ out, pages, posts }) {
  const line = (title, path, description) => `- [${title}](${ORIGIN}${path}): ${description}`;
  const text = `# Qubit

> A fast, native Mac app for Kubernetes and SSH: every cluster resource, logs and exec, plus hosts, keys, SFTP and an end-to-end encrypted, post-quantum team vault. Free for one person; $60 a month per organization for a team on Qubit Cloud, and free on your own sync server. Apple silicon, macOS 13 or later.

## Product

${line("Home", "/", "What Qubit does, its security and its pricing")}
${pages.map((p) => line(p.title, p.path, p.description)).join("\n")}

## Compare

${posts.map((p) => line(p.title, `/blog/${p.slug}`, p.description)).join("\n")}

## Docs

- [Docs](${DOCS}): Using Qubit, self-hosting the sync server and how the vault is encrypted
- [Quickstart](${DOCS}/quickstart): From download to your first SSH session in a few minutes
- [Download](${DOWNLOAD}): Qubit for macOS, Apple silicon
`;
  await writeFile(join(out, "llms.txt"), text);
}
