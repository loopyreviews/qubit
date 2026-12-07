// The Markdown an AI assistant gets: llms-full.txt, and the Markdown copy of each landing page and
// post (src/app/md, for a request that asks for text/markdown). Built from each page's MDX source:
// Markdown passes through with its links made absolute, the comparison tables become Markdown
// tables, and screenshots drop out.
import { ORIGIN } from "./config";

const ENTITIES: Record<string, string> = { "&amp;": "&", "&lt;": "<", "&gt;": ">", "&quot;": '"', "&#39;": "'", "&nbsp;": " " };

const absolute = (href: string) => (href.startsWith("/") ? ORIGIN + href : href);

function text(html: string) {
  return html
    .replace(/<Yes \/>/g, "Yes")
    .replace(/<No \/>/g, "No")
    .replace(/<code>([\s\S]*?)<\/code>/g, "`$1`")
    .replace(/<strong>([\s\S]*?)<\/strong>/g, "**$1**")
    .replace(/<a [^>]*href="([^"]+)"[^>]*>([\s\S]*?)<\/a>/g, (_, href, label) => `[${label}](${absolute(href)})`)
    .replace(/<[^>]+>/g, "")
    .replace(/&[a-z0-9#]+;/g, (entity) => ENTITIES[entity] ?? entity)
    .replace(/\s+/g, " ")
    .trim();
}

function table(html: string) {
  const rows = [...html.matchAll(/<tr>([\s\S]*?)<\/tr>/g)].map(([, row]) =>
    [...row.matchAll(/<t[hd][^>]*>([\s\S]*?)<\/t[hd]>/g)].map(([, cell]) => text(cell) || " "),
  );
  if (rows.length === 0) return "";
  const rule = rows[0].map(() => "---");
  return [rows[0], rule, ...rows.slice(1)].map((cells) => `| ${cells.join(" | ")} |`).join("\n");
}

/** One page's MDX body as plain Markdown. */
export function plain(body: string) {
  return body
    .trim()
    .split(/\n{2,}/)
    .map((block) => {
      if (block.startsWith("<Shot")) return "";
      if (block.startsWith('<div class="table-wrap">')) return table(block);
      if (block.startsWith("<")) return text(block);
      return block.replace(/\]\((\/[^)]*)\)/g, (_, href) => `](${absolute(href)})`);
    })
    .filter(Boolean)
    .join("\n\n");
}

export interface Section {
  title: string;
  path: string;
  description: string;
  body: string;
  faq?: { q: string; a: string }[];
}

/** A page as a section of llms-full.txt, and as its own Markdown copy. */
export function section({ title, path, description, body, faq = [] }: Section) {
  const questions = faq.map((item) => `### ${item.q}\n\n${item.a}`).join("\n\n");
  return [`# ${title}`, `URL: ${ORIGIN}${path}`, `> ${description}`, plain(body), questions && `## Questions\n\n${questions}`]
    .filter(Boolean)
    .join("\n\n");
}
