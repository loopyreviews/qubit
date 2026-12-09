// A blog post (src/content/blog/<slug>.mdx). Each has its own route,
// src/app/(site)/(sub)/blog/<slug>/page.tsx, for the reason LandingPage.tsx gives.
import type { Metadata } from "next";
import { Fragment } from "react";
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
// A post's cover is an app screenshot; its name's prefix says which part of the app.
const COVER_ALT: Record<string, string> = {
  k8s: "Qubit's Kubernetes view",
  ssh: "Qubit's SSH view",
  org: "Qubit's organization settings",
};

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
  const { headline, description, date, updated, gradient, cover, faq = [] } = post.data;
  const path = `/blog/${post.id}`;
  const card = cardOf(post) ?? "og.jpg";
  return (
    <>
      <JsonLd
        data={{
          "@context": "https://schema.org",
          "@graph": [
            {
              "@type": "BlogPosting",
              headline,
              description,
              datePublished: date,
              dateModified: updated ?? date,
              image: `${ORIGIN}${image(card).src}`,
              mainEntityOfPage: `${ORIGIN}${path}`,
              author: PUBLISHER,
              publisher: PUBLISHER,
            },
            ...(faq.length
              ? [
                  {
                    "@type": "FAQPage",
                    mainEntity: faq.map((item) => ({ "@type": "Question", name: item.q, acceptedAnswer: { "@type": "Answer", text: item.a } })),
                  },
                ]
              : []),
          ],
        }}
      />
      <Article
        hero={{
          crumb: { label: "Blog", href: "/blog" },
          headline,
          description,
          gradient,
          cover,
          coverAlt: COVER_ALT[cover.split("-")[0]] ?? "A screenshot of Qubit",
        }}
        byline={
          <p className="post-meta">
            <time dateTime={date}>{dateLabel(date)}</time>
            {` · ${readingMinutes(post.body)} min read`}
          </p>
        }
        more={{ title: "More from the blog", posts: posts.filter((p) => p.id !== post.id) }}
      >
        <Mdx id={`blog/${post.id}`} source={post.body} />
        {faq.length ? (
          <>
            <h2 id="questions">Questions</h2>
            {faq.map((item) => (
              <Fragment key={item.q}>
                <h3>{item.q}</h3>
                <p>{item.a}</p>
              </Fragment>
            ))}
          </>
        ) : null}
      </Article>
    </>
  );
}
