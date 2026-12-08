import { readFile } from "node:fs/promises";
import path from "node:path";
import matter from "gray-matter";
import { DOCS } from "@/lib/site";
import nav from "@/content/docs/nav.json";

// The docs' sources: src/content/docs/**/*.mdx, one page each, and nav.json, the sidebar's groups
// in order. nav.json is also the list of pages that exist: a file it doesn't name is never served,
// which keeps a slug from reaching outside the folder.

export const CONTENT_DIR = path.join(process.cwd(), "src/content/docs");

/** `heading` is the page's H1 when it should differ from `title`, which stays the <title>. */
export type Frontmatter = { title: string; heading?: string; sidebarTitle?: string; description?: string; icon?: string };

export type NavPage = {
  /** "app/hosts"; the home page is "index". */
  id: string;
  slug: string[];
  href: string;
  /** The page's full title, from its frontmatter. */
  title: string;
  /** The sidebar's shorter name, when the frontmatter gives one. */
  label: string;
  description?: string;
  icon?: string;
  group: string;
};

export type NavGroup = { group: string; icon: string; pages: NavPage[] };

const dev = process.env.NODE_ENV !== "production";

export function hrefFor(id: string): string {
  return id === "index" ? DOCS : `${DOCS}/${id}`;
}

export function idFor(slug: string[]): string | null {
  if (slug.length === 0) return "index";
  // /docs/index is the home page's file, not a URL.
  if (slug.length === 1 && slug[0] === "index") return null;
  return slug.join("/");
}

/** The raw MDX of a page that nav.json lists, or null. */
export async function readSource(id: string): Promise<string | null> {
  const ids = new Set(nav.groups.flatMap((g) => g.pages));
  if (!ids.has(id)) return null;
  try {
    return await readFile(path.join(CONTENT_DIR, `${id}.mdx`), "utf8");
  } catch {
    return null;
  }
}

async function loadNav(): Promise<NavGroup[]> {
  return Promise.all(
    nav.groups.map(async (g) => ({
      group: g.group,
      icon: g.icon,
      pages: await Promise.all(
        g.pages.map(async (id): Promise<NavPage> => {
          const source = await readSource(id);
          if (source === null) throw new Error(`docs: nav.json lists ${id}, but src/content/docs/${id}.mdx is missing`);
          const fm = matter(source).data as Frontmatter;
          return {
            id,
            slug: id === "index" ? [] : id.split("/"),
            href: hrefFor(id),
            title: fm.title,
            label: fm.sidebarTitle ?? fm.title,
            description: fm.description,
            icon: fm.icon,
            group: g.group,
          };
        }),
      ),
    })),
  );
}

let navCache: Promise<NavGroup[]> | undefined;

/** The sidebar: groups of pages, in order. Read once per process (per request in development). */
export function getNav(): Promise<NavGroup[]> {
  if (dev) return loadNav();
  navCache ??= loadNav().catch((error) => {
    navCache = undefined;
    throw error;
  });
  return navCache;
}

/** Every page in navigation order. */
export async function getPages(): Promise<NavPage[]> {
  return (await getNav()).flatMap((g) => g.pages);
}
