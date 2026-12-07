import { getCompiledDoc } from "./compile";
import { getPages } from "./content";

// What the search box searches: every page's title, description and h2/h3 headings. The headings
// come from the compiled page (its table of contents), so their ids are exactly the rendered ones.

export type SearchEntry = {
  href: string;
  title: string;
  /** The sidebar's shorter name, when the page has one; matched as well as the title. */
  label?: string;
  group: string;
  description?: string;
  headings: { id: string; text: string }[];
};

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
        headings: ((await getCompiledDoc(p.id))?.toc ?? []).map(({ id, text }) => ({ id, text })),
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
