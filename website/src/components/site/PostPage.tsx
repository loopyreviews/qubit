// A blog post (src/content/blog/<slug>.mdx). Each has its own route,
// src/app/(site)/(sub)/blog/<slug>/page.tsx, for the reason LandingPage.tsx gives.
import type { Metadata } from "next";
import { ORIGIN, PUBLISHER } from "@/lib/site/config";
import { dateLabel, getPost, getPosts, readingMinutes, type Post } from "@/lib/site/content";
import { hasImage, image } from "@/lib/site/images";
import { pageMetadata } from "@/lib/site/meta";
import Article from "./Article";
import JsonLd from "./JsonLd";
import Mdx from "./Mdx";

async function load(slug: string) {
  const post = await getPost(slug);
  if (!post) throw new Error(`No post src/content/blog/${slug}.mdx`);
  return post;
}

// Its own social card (tools/blog-images.py), or the site's until one is drawn.
const cardOf = (post: Post) => (hasImage(`og-${post.id}.jpg`) ? `og-${post.id}.jpg` : null);

export async function postMetadata(slug: string): Promise<Metadata> {
  const post = await load(slug);
  const own = cardOf(post);
  return pageMetadata({
    title: `${post.data.headline} · Qubit`,
    description: post.data.description,
    path: `/blog/${post.id}`,
    card: own ?? undefined,
    cardAlt: own ? `${post.data.title}, over Qubit on a gradient.` : undefined,
    type: "article",
  });
}

export default async function PostPage({ slug }: { slug: string }) {
  const [post, posts] = await Promise.all([load(slug), getPosts()]);
  const { headline, description, date, updated, gradient, cover } = post.data;
  const path = `/blog/${post.id}`;
  const card = cardOf(post) ?? "og.jpg";
  return (
    <>
      <JsonLd
        data={{
          "@context": "https://schema.org",
          "@type": "BlogPosting",
          headline,
          description,
          datePublished: date,
          dateModified: updated ?? date,
          image: `${ORIGIN}${image(card).src}`,
          mainEntityOfPage: `${ORIGIN}${path}`,
          author: PUBLISHER,
          publisher: PUBLISHER,
        }}
      />
      <Article
        hero={{
          crumb: { label: "Blog", href: "/blog" },
          headline,
          description,
          gradient,
          cover,
          coverAlt: `Qubit's ${cover.startsWith("k8s") ? "Kubernetes" : "SSH"} view`,
        }}
        byline={
          <p className="post-meta">
            <time dateTime={date}>{dateLabel(date)}</time>
            {` · ${readingMinutes(post.body)} min read`}
          </p>
        }
        more={{ title: "More comparisons", posts: posts.filter((p) => p.id !== post.id) }}
      >
        <Mdx id={`blog/${post.id}`} source={post.body} />
      </Article>
    </>
  );
}
