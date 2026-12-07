import { defineCollection } from "astro:content";
import { z } from "astro/zod";
import { glob } from "astro/loaders";

const gradient = z.enum(["sky", "mint", "lilac", "peach", "dusk"]);

/** Comparisons: /blog/<slug>. Newest first by `date`; `cover` names a screenshot pair in src/assets. */
const blog = defineCollection({
  loader: glob({ pattern: "*.mdx", base: "./src/content/blog" }),
  schema: z.object({
    title: z.string(),
    headline: z.string(),
    description: z.string(),
    date: z.iso.date(),
    updated: z.iso.date().optional(),
    gradient,
    cover: z.string(),
  }),
});

/** Landing pages: /<slug>, each ending with its questions as an FAQ (and FAQPage JSON-LD). */
const landing = defineCollection({
  loader: glob({ pattern: "*.mdx", base: "./src/content/landing" }),
  schema: z.object({
    title: z.string(),
    headline: z.string(),
    description: z.string(),
    date: z.iso.date(),
    updated: z.iso.date().optional(),
    gradient,
    cover: z.string(),
    coverAlt: z.string(),
    faq: z.array(z.object({ q: z.string(), a: z.string() })),
  }),
});

export const collections = { blog, landing };
