// A page's <head>: title, description, canonical URL and social cards, as Next metadata.
import type { Metadata } from "next";
import { ORIGIN } from "./config";
import { image } from "./images";

export interface Meta {
  title: string;
  description: string;
  /** The page's path, for its canonical and og:url. */
  path: string;
  /** The social card in src/assets, 1200×630. */
  card?: string;
  cardAlt?: string;
  type?: "website" | "article";
  noindex?: boolean;
}

export function pageMetadata({
  title,
  description,
  path,
  card = "og.jpg",
  cardAlt = "Qubit's cluster overview on a pastel blue gradient.",
  type = "website",
  noindex = false,
}: Meta): Metadata {
  const url = `${ORIGIN}${path}`;
  const cardUrl = `${ORIGIN}${image(card).src}`;
  const rss = { "application/rss+xml": [{ url: "/blog/feed.xml", title: "Qubit blog" }] };
  if (noindex) return { title, description, robots: { index: false }, alternates: { types: rss } };
  return {
    title,
    description,
    alternates: { canonical: url, types: rss },
    openGraph: {
      type,
      siteName: "Qubit",
      url,
      title,
      description,
      images: [{ url: cardUrl, width: 1200, height: 630, alt: cardAlt }],
    },
    twitter: { card: "summary_large_image", title, description, images: [cardUrl] },
  };
}
