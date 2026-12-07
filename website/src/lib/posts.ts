import { getCollection, type CollectionEntry } from "astro:content";

export type Post = CollectionEntry<"blog">;
export type Landing = CollectionEntry<"landing">;

/** Newest first; posts from the same day by title. */
export async function getPosts(): Promise<Post[]> {
  const posts = await getCollection("blog");
  return posts.sort((a, b) => b.data.date.localeCompare(a.data.date) || a.data.title.localeCompare(b.data.title));
}

export const getLanding = () => getCollection("landing");

/** Cards for a three-column grid: whole rows only, at most two. */
export function fullRows<T>(posts: T[], columns = 3, rows = 2): T[] {
  const count = Math.min(posts.length - (posts.length % columns), columns * rows);
  return posts.slice(0, Math.max(count, Math.min(posts.length, columns)));
}

export const dateLabel = (iso: string) =>
  new Date(`${iso}T00:00:00Z`).toLocaleDateString("en-US", { year: "numeric", month: "long", day: "numeric", timeZone: "UTC" });

/** At 230 words a minute, counting what a reader sees (not tags or Markdown marks). */
export function readingMinutes(body: string) {
  const words = body
    .replace(/<Shot[^>]*>([\s\S]*?)<\/Shot>/g, " $1 ")
    .replace(/<No \/>/g, " – ")
    .replace(/<[^>]+>/g, " ")
    .replace(/[#*`]|\]\([^)]*\)|\[/g, " ")
    .split(/\s+/)
    .filter(Boolean).length;
  return Math.max(1, Math.round(words / 230));
}

/** The last time anything on the blog changed. */
export const latest = (posts: Post[]) => posts.map((p) => p.data.updated ?? p.data.date).sort().at(-1)!;
