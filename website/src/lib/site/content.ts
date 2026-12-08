// The blog's posts and the landing pages: MDX files in src/content/{blog,landing}, read at request
// time (next.config.ts traces src/content into the standalone build) so their source is also there
// for the Markdown copies and llms-full.txt.
import { existsSync } from "node:fs";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import matter from "gray-matter";

export type Gradient = "sky" | "mint" | "lilac" | "peach" | "dusk";

/** Comparisons: /blog/<slug>. Newest first by `date`; `cover` names a screenshot pair in src/assets. */
export interface PostData {
  title: string;
  headline: string;
  description: string;
  date: string;
  updated?: string;
  gradient: Gradient;
  cover: string;
  /** Questions the post ends with, as an FAQ (and FAQPage JSON-LD). */
  faq?: Faq[];
}

export type Faq = { q: string; a: string };

/** Landing pages: /<slug>, each ending with its questions as an FAQ (and FAQPage JSON-LD). */
export interface LandingData extends PostData {
  coverAlt: string;
  faq: Faq[];
}

export interface Entry<T> {
  id: string;
  data: T;
  /** The MDX after the frontmatter. */
  body: string;
}

export type Post = Entry<PostData>;
export type Landing = Entry<LandingData>;

const ROOT = path.join(process.cwd(), "src/content");
const GRADIENTS = new Set(["sky", "mint", "lilac", "peach", "dusk"]);
const DATE = /^\d{4}-\d{2}-\d{2}$/;

// YAML reads an unquoted date as a Date; the site wants the ISO day.
const day = (value: unknown) => (value instanceof Date ? value.toISOString().slice(0, 10) : value);

function check(file: string, data: Record<string, unknown>, landing: boolean) {
  const fail = (why: string) => {
    throw new Error(`src/content/${file}: ${why}`);
  };
  for (const key of ["title", "headline", "description", "cover", ...(landing ? ["coverAlt"] : [])]) {
    if (typeof data[key] !== "string") fail(`${key} must be a string`);
  }
  data.date = day(data.date);
  if (data.updated !== undefined) data.updated = day(data.updated);
  // A post's <title> is "<headline> · Qubit"; keep it under the 70 characters search results show.
  if (!landing && typeof data.headline === "string" && data.headline.length > 62) fail("headline must be 62 characters or fewer");
  if (typeof data.date !== "string" || !DATE.test(data.date)) fail("date must be YYYY-MM-DD");
  if (data.updated !== undefined && (typeof data.updated !== "string" || !DATE.test(data.updated))) fail("updated must be YYYY-MM-DD");
  if (!GRADIENTS.has(data.gradient as string)) fail(`gradient must be one of ${[...GRADIENTS].join(", ")}`);
  const faqOk = Array.isArray(data.faq) && data.faq.every((f) => typeof f?.q === "string" && typeof f?.a === "string");
  if ((landing || data.faq !== undefined) && !faqOk) fail("faq must be a list of { q, a }");
}

// Each post and landing page has its own route (src/components/site/LandingPage.tsx says why).
// Where the sources are at hand (development, and `next build`, which prerenders the sitemap),
// a file without one fails loudly instead of becoming a link to a 404.
const ROUTES = path.join(process.cwd(), "src/app/(site)/(sub)");
function checkRoute(collection: "blog" | "landing", id: string) {
  if (!existsSync(ROUTES)) return;
  const route = path.join(ROUTES, collection === "blog" ? "blog" : "", id, "page.tsx");
  if (!existsSync(route)) {
    throw new Error(`src/content/${collection}/${id}.mdx has no route: add ${path.relative(process.cwd(), route)} (copy a sibling's)`);
  }
}

async function load<T>(collection: "blog" | "landing"): Promise<Entry<T>[]> {
  const dir = path.join(ROOT, collection);
  const files = (await readdir(dir)).filter((f) => f.endsWith(".mdx")).sort();
  for (const f of files) checkRoute(collection, f.slice(0, -".mdx".length));
  return Promise.all(
    files.map(async (file) => {
      const { data, content } = matter(await readFile(path.join(dir, file), "utf8"));
      check(`${collection}/${file}`, data, collection === "landing");
      return { id: file.slice(0, -".mdx".length), data: data as T, body: content };
    }),
  );
}

// The files don't change while the server runs, so each collection is read once (in development,
// on every request, so edits show up).
const cache = new Map<string, Promise<Entry<unknown>[]>>();
function collection<T>(name: "blog" | "landing"): Promise<Entry<T>[]> {
  if (process.env.NODE_ENV === "development") return load<T>(name);
  let entries = cache.get(name);
  if (!entries) {
    entries = load(name);
    entries.catch(() => cache.delete(name));
    cache.set(name, entries);
  }
  return entries as Promise<Entry<T>[]>;
}

/** Newest first; posts from the same day by title. */
export async function getPosts(): Promise<Post[]> {
  const posts = await collection<PostData>("blog");
  return [...posts].sort((a, b) => b.data.date.localeCompare(a.data.date) || a.data.title.localeCompare(b.data.title));
}

/** A post comparing Qubit with another tool (`qubit-vs-<tool>`); the rest are how-tos. */
export const isComparison = (post: Post) => post.id.startsWith("qubit-vs-");

/** The comparisons, newest first: what "Compare Qubit" lists on the home and landing pages. */
export const getComparisons = async () => (await getPosts()).filter(isComparison);

export const getLanding = () => collection<LandingData>("landing");

export const getPost = async (slug: string) => (await getPosts()).find((p) => p.id === slug);
export const getLandingPage = async (slug: string) => (await getLanding()).find((p) => p.id === slug);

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
