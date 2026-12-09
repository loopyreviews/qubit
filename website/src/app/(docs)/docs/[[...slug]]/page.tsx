import { ArrowLeft, ArrowRight } from "lucide-react";
import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import og from "@/assets/og.jpg";
import { CopyPage } from "@/components/docs/copy-page";
import { Toc } from "@/components/docs/toc";
import { getCompiledDoc } from "@/lib/docs/compile";
import { getPages, hrefFor, idFor } from "@/lib/docs/content";
import { NAME, SITE } from "@/lib/site";

type Props = { params: Promise<{ slug?: string[] }> };

async function load(params: Props["params"]) {
  const { slug = [] } = await params;
  const id = idFor(slug);
  if (id === null) notFound();
  const doc = await getCompiledDoc(id);
  if (!doc) notFound();
  return { id, doc };
}

export async function generateMetadata({ params }: Props): Promise<Metadata> {
  const { id, doc } = await load(params);
  const { title, description } = doc.frontmatter;
  const url = `${SITE}${hrefFor(id)}`;
  return {
    // The home page's title already names Qubit.
    title: id === "index" ? { absolute: title } : title,
    description,
    alternates: { canonical: url },
    openGraph: {
      type: "article",
      url,
      siteName: NAME,
      title,
      description,
      images: [{ url: og.src, width: og.width, height: og.height }],
    },
    twitter: { card: "summary_large_image", title, description, images: [og.src] },
  };
}

export default async function DocPage({ params }: Props) {
  const { id, doc } = await load(params);
  const { title, heading, description } = doc.frontmatter;
  const pages = await getPages();
  const at = pages.findIndex((p) => p.id === id);
  const prev = at > 0 ? pages[at - 1] : undefined;
  const next = at >= 0 && at < pages.length - 1 ? pages[at + 1] : undefined;

  return (
    <>
      <main className="docs-main" id="content">
        <article className="doc">
          <header className="doc-head">
            <div className="doc-title-row">
              <h1>{heading ?? title}</h1>
              <CopyPage href={hrefFor(id)} />
            </div>
            {description && <p className="doc-lede">{description}</p>}
          </header>
          <div className="prose">{doc.content}</div>
          {(prev || next) && (
            <nav className="pager" aria-label="Pages">
              {prev ? (
                <Link href={prev.href} className="pager-link pager-prev" rel="prev">
                  <ArrowLeft size={16} strokeWidth={2} aria-hidden="true" />
                  <span>{prev.label}</span>
                </Link>
              ) : (
                <span />
              )}
              {next && (
                <Link href={next.href} className="pager-link pager-next" rel="next">
                  <span>{next.label}</span>
                  <ArrowRight size={16} strokeWidth={2} aria-hidden="true" />
                </Link>
              )}
            </nav>
          )}
        </article>
      </main>
      <aside className="toc-col">{doc.toc.length > 1 && <Toc items={doc.toc} />}</aside>
    </>
  );
}
