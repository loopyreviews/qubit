// llms-full.txt: the landing pages and the blog's posts in full, as plain Markdown, so an AI
// assistant can read everything the site says in one request. Each page is also written beside its
// HTML as <page>.md, which src/worker.js serves to a request that asks for text/markdown.
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { ORIGIN } from "../blog/render.mjs";

const ENTITIES = { "&amp;": "&", "&lt;": "<", "&gt;": ">", "&quot;": '"', "&#39;": "'", "&nbsp;": " " };

function text(html) {
  return html
    .replace(/<code>([\s\S]*?)<\/code>/g, "`$1`")
    .replace(/<strong>([\s\S]*?)<\/strong>/g, "**$1**")
    .replace(/<a [^>]*href="([^"]+)"[^>]*>([\s\S]*?)<\/a>/g, (_, href, label) => `[${label}](${href.startsWith("/") ? ORIGIN + href : href})`)
    .replace(/<[^>]+>/g, "")
    .replace(/&[a-z0-9#]+;/g, (entity) => ENTITIES[entity] ?? entity)
    .replace(/\s+/g, " ")
    .trim();
}

function table(html) {
  const rows = [...html.matchAll(/<tr>([\s\S]*?)<\/tr>/g)].map(([, row]) =>
    [...row.matchAll(/<t[hd][^>]*>([\s\S]*?)<\/t[hd]>/g)].map(([, cell]) => text(cell) || " "),
  );
  if (rows.length === 0) return "";
  const rule = rows[0].map(() => "---");
  return [rows[0], rule, ...rows.slice(1)].map((cells) => `| ${cells.join(" | ")} |`).join("\n");
}

/** One article body (a landing page's or a post's source HTML) as Markdown. */
function markdown(body) {
  const blocks = body
    .replace(/<x-shot[\s\S]*?<\/x-shot>/g, "")
    .replaceAll("[y]", "Yes")
    .replaceAll("[n]", "No")
    .match(/<(h2|h3|p|ul|ol|div class="table-wrap")[^>]*>[\s\S]*?<\/(h2|h3|p|ul|ol|div)>/g) ?? [];
  return blocks
    .map((block) => {
      if (block.startsWith("<h2")) return `## ${text(block)}`;
      if (block.startsWith("<h3")) return `### ${text(block)}`;
      if (block.startsWith("<div")) return table(block);
      if (block.startsWith("<ul") || block.startsWith("<ol")) {
        return [...block.matchAll(/<li>([\s\S]*?)<\/li>/g)].map(([, item]) => `- ${text(item)}`).join("\n");
      }
      return text(block);
    })
    .filter(Boolean)
    .join("\n\n");
}

function section({ title, path, description, body, faq = [] }) {
  const questions = faq.map((item) => `### ${item.q}\n\n${item.a}`).join("\n\n");
  return [`# ${title}`, `URL: ${ORIGIN}${path}`, `> ${description}`, markdown(body), questions && `## Questions\n\n${questions}`]
    .filter(Boolean)
    .join("\n\n");
}

/** Writes dist/llms-full.txt from the landing pages and posts the build already rendered. */
export async function writeLlmsFull({ root, out, pages, posts }) {
  const sections = [];
  for (const page of pages) {
    const body = await readFile(join(root, "pages", `${page.slug}.html`), "utf8");
    const markdown = section({ title: page.headline, path: page.path, description: page.description, body, faq: page.faq });
    sections.push(markdown);
    await writeFile(join(out, `${page.slug}.md`), `${markdown}\n`);
  }
  await mkdir(join(out, "blog"), { recursive: true });
  for (const post of posts) {
    const body = await readFile(join(root, "blog", "posts", `${post.slug}.html`), "utf8");
    const markdown = section({ title: post.headline ?? post.title, path: `/blog/${post.slug}`, description: post.description, body });
    sections.push(markdown);
    await writeFile(join(out, "blog", `${post.slug}.md`), `${markdown}\n`);
  }
  const intro = `# Qubit, in full

> A fast, native app for Kubernetes and SSH on macOS, Windows and Linux. This file holds every landing page and comparison on ${ORIGIN} as Markdown. The index is ${ORIGIN}/llms.txt; the docs are at https://docs.usequbit.app.`;
  await writeFile(join(out, "llms-full.txt"), `${[intro, ...sections].join("\n\n---\n\n")}\n`);
}
