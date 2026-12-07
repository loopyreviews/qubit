import GithubSlugger from "github-slugger";
import { getPages, readSource } from "./content";

// What the search box searches: every page's title, description and h2/h3 headings. Built from
// the sources (no compiling), with the ids rehype-slug gives the same headings.

export type SearchEntry = {
  href: string;
  title: string;
  /** The sidebar's shorter name, when the page has one; matched as well as the title. */
  label?: string;
  group: string;
  description?: string;
  headings: { id: string; text: string }[];
};

/** The text a heading line renders as: inline code, emphasis and links reduced to their words. */
function plain(markdown: string): string {
  // Code spans are literal: set them aside so the emphasis rules can't eat their underscores.
  const code: string[] = [];
  return markdown
    .replace(/`([^`]*)`/g, (_, c: string) => `\u0000${code.push(c) - 1}\u0000`)
    .replace(/!\[[^\]]*\]\([^)]*\)/g, "")
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\*\*(.+?)\*\*/g, "$1")
    .replace(/\*(.+?)\*/g, "$1")
    // Underscores are emphasis only at word edges (CommonMark): my_var_name stays as it is.
    .replace(/(^|\W)__(.+?)__(?=\W|$)/g, "$1$2")
    .replace(/(^|\W)_(.+?)_(?=\W|$)/g, "$1$2")
    .replace(/\\([\\`*_{}[\]()#+\-.!<>])/g, "$1")
    .replace(/\u0000(\d+)\u0000/g, (_, i: string) => code[Number(i)])
    .trim();
}

export function headingsOf(source: string): { id: string; text: string; depth: number }[] {
  const slugger = new GithubSlugger();
  const out: { id: string; text: string; depth: number }[] = [];
  let fence: string | null = null;
  for (const line of source.replace(/^---\n[\s\S]*?\n---\n/, "").split("\n")) {
    const f = line.match(/^\s*(```+|~~~+)/);
    if (f) {
      if (fence === null) fence = f[1];
      else if (f[1].startsWith(fence)) fence = null;
      continue;
    }
    if (fence !== null) continue;
    const h = line.match(/^\s*(#{1,6})\s+(.+?)\s*#*\s*$/);
    if (!h) continue;
    const text = plain(h[2]);
    const id = slugger.slug(text);
    out.push({ id, text, depth: h[1].length });
  }
  return out;
}

let cache: Promise<SearchEntry[]> | undefined;

export function getSearchIndex(): Promise<SearchEntry[]> {
  const build = async () =>
    Promise.all(
      (await getPages()).map(async (p) => ({
        href: p.href,
        title: p.title,
        label: p.label === p.title ? undefined : p.label,
        group: p.group,
        description: p.description,
        headings: headingsOf((await readSource(p.id)) ?? "")
          .filter((h) => h.depth === 2 || h.depth === 3)
          .map(({ id, text }) => ({ id, text })),
      })),
    );
  if (process.env.NODE_ENV !== "production") return build();
  // A failed build is not cached, so the next request tries again.
  cache ??= build().catch((error) => {
    cache = undefined;
    throw error;
  });
  return cache;
}
