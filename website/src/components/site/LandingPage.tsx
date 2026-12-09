// A landing page (src/content/landing/<slug>.mdx): the article, then its questions as an FAQ.
//
// Each one has its own route, src/app/(site)/(sub)/<slug>/page.tsx, rather than one dynamic
// [slug] route: with a dynamic route, an unknown URL would end in notFound(), which Next 16 renders
// in the browser only (the server sends an empty error shell). A URL no route matches gets the
// server-rendered 404 page (src/app/global-not-found.tsx) instead.
import type { Metadata } from "next";
import { Fragment } from "react";
import { ORIGIN } from "@/lib/site/config";
import { getComparisons, getLandingPage } from "@/lib/site/content";
import { pageMetadata } from "@/lib/site/meta";
import Article from "./Article";
import JsonLd from "./JsonLd";
import Mdx from "./Mdx";

async function load(slug: string) {
  const page = await getLandingPage(slug);
  if (!page) throw new Error(`No landing page src/content/landing/${slug}.mdx`);
  return page;
}

export async function landingMetadata(slug: string): Promise<Metadata> {
  const page = await load(slug);
  return pageMetadata({ title: `${page.data.title} · Qubit`, description: page.data.description, path: `/${page.id}` });
}

export default async function LandingPage({ slug }: { slug: string }) {
  const [page, posts] = await Promise.all([load(slug), getComparisons()]);
  const { headline, description, gradient, cover, coverAlt, faq } = page.data;
  const path = `/${page.id}`;
  return (
    <>
      <JsonLd
        data={{
          "@context": "https://schema.org",
          "@graph": [
            {
              "@type": "WebPage",
              "@id": `${ORIGIN}${path}`,
              url: `${ORIGIN}${path}`,
              name: headline,
              description,
              isPartOf: { "@id": `${ORIGIN}/#site` },
              about: { "@id": `${ORIGIN}/#org` },
            },
            {
              "@type": "FAQPage",
              mainEntity: faq.map((item) => ({ "@type": "Question", name: item.q, acceptedAnswer: { "@type": "Answer", text: item.a } })),
            },
          ],
        }}
      />
      <Article
        hero={{ crumb: { label: "Qubit", href: "/" }, headline, description, gradient, cover, coverAlt }}
        more={{ title: "Compare Qubit", posts }}
      >
        <Mdx id={`landing/${page.id}`} source={page.body} />
        <h2 id="questions">Questions</h2>
        {faq.map((item) => (
          <Fragment key={item.q}>
            <h3>{item.q}</h3>
            <p>{item.a}</p>
          </Fragment>
        ))}
      </Article>
    </>
  );
}
