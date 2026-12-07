// The blog: renders blog/posts/<slug>.html (article bodies) into dist/blog/<slug>.html and
// dist/blog/index.html, puts the post cards on the home page (<!-- blog:cards -->), and writes
// the sitemap. Pages reuse the home page's icon sprite, header and footer, so they stay in step.
//
// Shortcodes in a post body:
//   <x-shot name="ssh-hosts" g="mint" alt="…">Caption</x-shot>  a screenshot on a gradient
//                                                                (assets/blog-<name>-{light,dark}.webp)
//   [y] / [n]                                                   yes / no in a comparison table
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";

export const ORIGIN = "https://usequbit.app";
// The download page, which starts the visitor's download (pages/download.mjs).
const DOWNLOAD = "/download?auto";
const DOCS = "https://docs.usequbit.app";
// Every blog screenshot is a 1600x1013 window capture (tools/blog-images.py checks).
const SHOT_W = 1600;
const SHOT_H = 1013;

export const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);

const dateLabel = (iso) =>
  new Date(`${iso}T00:00:00Z`).toLocaleDateString("en-US", { year: "numeric", month: "long", day: "numeric", timeZone: "UTC" });

function readingMinutes(html) {
  const words = html.replace(/<[^>]+>/g, " ").split(/\s+/).filter(Boolean).length;
  return Math.max(1, Math.round(words / 230));
}

export function picture(name, alt, { cls = "", lazy = true } = {}) {
  return (
    `<picture><source srcset="/assets/blog-${name}-dark.webp" media="(prefers-color-scheme: dark)">` +
    `<img class="shot${cls ? ` ${cls}` : ""}" src="/assets/blog-${name}-light.webp" width="${SHOT_W}" height="${SHOT_H}" alt="${esc(alt)}"${lazy ? ' loading="lazy"' : ""}></picture>`
  );
}

function expand(body) {
  return body
    .replace(/<x-shot\s+name="([a-z0-9-]+)"\s+g="([a-z]+)"\s+alt="([^"]*)">([\s\S]*?)<\/x-shot>/g, (_, name, g, alt, cap) =>
      `<figure class="render"><div class="render-stage pearl g-${g}">${picture(name, alt)}</div>` +
      (cap.trim() ? `<figcaption>${cap.trim()}</figcaption>` : "") +
      `</figure>`,
    )
    .replaceAll("[y]", '<svg class="ico ico-line yes" role="img" aria-label="Yes"><use href="#i-check"/></svg>')
    .replaceAll("[n]", '<span class="no" role="img" aria-label="No">–</span>');
}

/** Cards for a three-column grid: whole rows only, at most two, newest first (posts.json's order). */
export function fullRows(posts, columns = 3, rows = 2) {
  const count = Math.min(posts.length - (posts.length % columns), columns * rows);
  return posts.slice(0, Math.max(count, Math.min(posts.length, columns)));
}

/** The index's lead card spans two columns only where it still leaves every row full. */
const indexLead = (count) => `${count % 3 === 2 ? " lead-3" : ""}${count % 2 === 1 ? " lead-2" : ""}`;

/** A post's card: its cover (a screenshot on the post's gradient), title, summary and date. */
export function card(post, { level = "h3", lazy = true } = {}) {
  return `<a class="post-card" href="/blog/${post.slug}">
  <div class="cover pearl g-${post.gradient}" aria-hidden="true">${picture(post.cover, "", { lazy })}</div>
  <div class="post-card-body">
    <${level}>${esc(post.title)}</${level}>
    <p>${esc(post.description)}</p>
    <p class="post-meta"><time datetime="${post.date}">${dateLabel(post.date)}</time></p>
  </div>
</a>`;
}

export function head({ title, description, path, image, imageAlt, type, jsonld }) {
  const url = `${ORIGIN}${path}`;
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(title)}</title>
<meta name="description" content="${esc(description)}">
<meta name="color-scheme" content="light dark">
<meta name="theme-color" content="#ffffff" media="(prefers-color-scheme: light)">
<meta name="theme-color" content="#000000" media="(prefers-color-scheme: dark)">
<link rel="canonical" href="${url}">
<link rel="icon" href="/assets/favicon.ico" sizes="32x32">
<link rel="icon" href="/assets/icon.svg" type="image/svg+xml">
<link rel="icon" href="/assets/favicon-32.png" type="image/png" sizes="32x32">
<link rel="apple-touch-icon" href="/assets/apple-touch-icon.png">
<link rel="preload" href="/assets/inter.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/assets/styles.css">
<link rel="alternate" type="application/rss+xml" title="Qubit blog" href="/blog/feed.xml">
<meta property="og:type" content="${type}">
<meta property="og:site_name" content="Qubit">
<meta property="og:url" content="${url}">
<meta property="og:title" content="${esc(title)}">
<meta property="og:description" content="${esc(description)}">
<meta property="og:image" content="${ORIGIN}${image}">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta property="og:image:alt" content="${esc(imageAlt)}">
<meta name="twitter:card" content="summary_large_image">
<meta name="twitter:title" content="${esc(title)}">
<meta name="twitter:description" content="${esc(description)}">
<meta name="twitter:image" content="${ORIGIN}${image}">
<script type="application/ld+json">${JSON.stringify(jsonld).replace(/</g, "\\u003c")}</script>
</head>
<body class="sub">`;
}

export function cta() {
  return `<section class="tile dark post-cta" aria-labelledby="cta-title">
    <div>
      <h2 class="title" id="cta-title">Try Qubit</h2>
      <p class="lede">Free for one person. $60 a month for a team on Qubit Cloud, and free on your own server.</p>
    </div>
    <div class="cta">
      <a class="btn btn-sm btn-light" href="${DOWNLOAD}"><svg class="ico ico-line ico-down" aria-hidden="true"><use href="#i-down"/></svg>Download</a>
      <a class="btn btn-sm btn-ghost" href="${DOCS}/quickstart">Quickstart<svg class="ico ico-line" aria-hidden="true"><use href="#i-arrow"/></svg></a>
    </div>
  </section>`;
}

/** The home page's icon sprite, header and footer, shared by every other page so they stay in step. */
export function chrome(home) {
  // Its in-page links point back at the home page.
  const pick = (re, what) => {
    const m = home.match(re);
    if (!m) throw new Error(`site: no ${what} in index.html`);
    return m[0].replace(/(<a\b[^>]*\shref=")#/g, "$1/#");
  };
  const sprite = pick(/<svg class="sprite"[\s\S]*?\n<\/svg>/, "icon sprite");
  const header = pick(/<header class="top"[\s\S]*?<\/header>/, "header").replace('class="top"', 'class="top shown"');
  const footer = pick(/<footer class="foot">[\s\S]*?<\/footer>/, "footer");
  const tail = `${footer}\n\n<script src="/assets/site.js" defer></script>\n</body>\n</html>\n`;
  return { sprite, header, tail };
}

// Icons site.js adds after load (the account menu), which no page's markup names.
const RUNTIME_ICONS = ["i-user", "i-logout"];

/** Drops the sprite's symbols a page never uses, so the shared sprite doesn't outweigh the page's
 * text; the home page keeps the whole sprite. */
export function trimSprite(html) {
  const sprite = html.match(/<svg class="sprite"[\s\S]*?\n<\/svg>/);
  if (!sprite) return html;
  const rest = html.replace(sprite[0], "");
  const used = new Set([...rest.matchAll(/href="#([\w-]+)"/g)].map((m) => m[1]).concat(RUNTIME_ICONS));
  const symbols = [...sprite[0].matchAll(/<symbol id="([\w-]+)"[\s\S]*?<\/symbol>/g)]
    .filter((m) => used.has(m[1]))
    .map((m) => `  ${m[0]}`);
  const trimmed = `<svg class="sprite" aria-hidden="true" focusable="false">\n${symbols.join("\n")}\n</svg>`;
  return html.replace(sprite[0], trimmed);
}

/** Renders the blog; `pages` (from pages/render.mjs) and `extra` ({ path, date }) join the sitemap.
 * Returns the posts. */
export async function buildBlog({ root, out, pages = [], extra = [] }) {
  const posts = JSON.parse(await readFile(join(root, "blog", "posts.json"), "utf8"));
  const home = await readFile(join(out, "index.html"), "utf8");
  const { sprite, header, tail } = chrome(home);

  await mkdir(join(out, "blog"), { recursive: true });
  const publisher = { "@type": "Organization", name: "Qubit", url: ORIGIN, logo: `${ORIGIN}/apple-touch-icon.png` };

  for (const post of posts) {
    const body = expand(await readFile(join(root, "blog", "posts", `${post.slug}.html`), "utf8"));
    const path = `/blog/${post.slug}`;
    const image = `/assets/og-${post.slug}.jpg`;
    const others = posts.filter((p) => p.slug !== post.slug);
    const page = `${head({
      title: `${post.headline} · Qubit`,
      description: post.description,
      path,
      image,
      imageAlt: `${post.title}, over Qubit on a gradient.`,
      type: "article",
      jsonld: {
        "@context": "https://schema.org",
        "@type": "BlogPosting",
        headline: post.headline,
        description: post.description,
        datePublished: post.date,
        dateModified: post.updated ?? post.date,
        image: `${ORIGIN}${image}`,
        mainEntityOfPage: `${ORIGIN}${path}`,
        author: publisher,
        publisher,
      },
    })}
${sprite}

${header}

<main>
  <section class="post-hero" aria-labelledby="post-title">
    <div class="tile post-hero-copy">
      <a class="crumb" href="/blog"><svg class="ico ico-line" aria-hidden="true"><use href="#i-chev"/></svg>Blog</a>
      <h1 id="post-title">${esc(post.headline)}</h1>
      <p class="lede">${esc(post.description)}</p>
      <p class="post-meta"><time datetime="${post.date}">${dateLabel(post.date)}</time> · ${readingMinutes(body)} min read</p>
    </div>
    <div class="tile cover cover-hero pearl g-${post.gradient}">${picture(post.cover, `Qubit's ${post.cover.startsWith("k8s") ? "Kubernetes" : "SSH"} view`, { cls: "rise", lazy: false })}</div>
  </section>

  <article class="tile prose">
${body}
  </article>

  ${cta()}

  <section class="tile more" aria-labelledby="more-title">
    <h2 class="title" id="more-title">More comparisons</h2>
    <div class="post-grid">
${fullRows(others).map((p) => card(p)).join("\n")}
    </div>
  </section>
</main>

${tail}`;
    await writeFile(join(out, "blog", `${post.slug}.html`), trimSprite(page));
  }

  const index = `${head({
    title: "Blog · Qubit",
    description: "How Qubit compares with Termius, Lens, Infisical, Teleport, k9s and Headlamp, and what's new in Qubit.",
    path: "/blog",
    image: "/assets/og.jpg",
    imageAlt: "Qubit's cluster overview on a pastel blue gradient.",
    type: "website",
    jsonld: {
      "@context": "https://schema.org",
      "@type": "Blog",
      name: "Qubit blog",
      url: `${ORIGIN}/blog`,
      publisher,
      blogPost: posts.map((p) => ({ "@type": "BlogPosting", headline: p.headline, url: `${ORIGIN}/blog/${p.slug}`, datePublished: p.date })),
    },
  })}
${sprite}

${header}

<main>
  <section class="tile blog-head" aria-labelledby="blog-title">
    <h1 id="blog-title">Blog</h1>
    <p class="lede">How Qubit compares with Termius, Lens, Infisical, Teleport, k9s and Headlamp, and what's new in Qubit. Qubit is a native app for SSH hosts, terminals and Kubernetes on Mac, Windows and Linux, with an end-to-end encrypted vault you can share with your team.</p>
  </section>
  <section class="post-grid post-grid-index${indexLead(posts.length)}" aria-label="Posts">
${posts.map((p, i) => card(p, { level: "h2", lazy: i > 2 })).join("\n")}
  </section>
  ${cta()}
</main>

${tail}`;
  await writeFile(join(out, "blog", "index.html"), trimSprite(index));

  // The home page's "Compare" row.
  if (!home.includes("<!-- blog:cards -->")) throw new Error("blog: no <!-- blog:cards --> in index.html");
  await writeFile(join(out, "index.html"), home.replace("<!-- blog:cards -->", fullRows(posts).map((p) => card(p)).join("\n")));

  const latest = posts.map((p) => p.updated ?? p.date).sort().at(-1);
  const urls = [
    ["/", latest],
    ["/blog", latest],
    ...pages.map((p) => [p.path, p.updated ?? p.date]),
    ...extra.map((p) => [p.path, p.date ?? latest]),
    ...posts.map((p) => [`/blog/${p.slug}`, p.updated ?? p.date]),
  ];
  await writeFile(
    join(out, "sitemap.xml"),
    `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${urls
      .map(([u, d]) => `  <url><loc>${ORIGIN}${u}</loc><lastmod>${d}</lastmod></url>`)
      .join("\n")}\n</urlset>\n`,
  );

  await writeFile(
    join(out, "blog", "feed.xml"),
    `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:atom="http://www.w3.org/2005/Atom">
<channel>
  <title>Qubit blog</title>
  <link>${ORIGIN}/blog</link>
  <atom:link href="${ORIGIN}/blog/feed.xml" rel="self" type="application/rss+xml"/>
  <description>How Qubit compares, and what's new.</description>
  <language>en</language>
${posts
  .map(
    (p) => `  <item>
    <title>${esc(p.headline)}</title>
    <link>${ORIGIN}/blog/${p.slug}</link>
    <guid>${ORIGIN}/blog/${p.slug}</guid>
    <pubDate>${new Date(`${p.date}T12:00:00Z`).toUTCString()}</pubDate>
    <description>${esc(p.description)}</description>
  </item>`,
  )
  .join("\n")}
</channel>
</rss>
`,
  );

  return posts;
}
