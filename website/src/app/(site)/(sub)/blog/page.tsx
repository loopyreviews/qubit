import Base from "@/components/site/Base";
import JsonLd from "@/components/site/JsonLd";
import PostCard from "@/components/site/PostCard";
import TryQubit from "@/components/site/TryQubit";
import { ORIGIN, PUBLISHER } from "@/lib/site/config";
import { getPosts } from "@/lib/site/content";
import { pageMetadata } from "@/lib/site/meta";

export const metadata = pageMetadata({
  title: "Blog · Qubit",
  description: "How Qubit compares with Lens, Freelens, OpenLens, Aptakube, k9s, Headlamp, Termius, Tabby, PuTTY, MobaXterm, WinSCP, Royal TSX, Warp, Teleport and Infisical, kubectl and SSH how-tos, and what's new in Qubit.",
  path: "/blog",
});

export default async function Blog() {
  const posts = await getPosts();
  // The lead card spans two columns only where that still leaves every row full.
  const lead = [posts.length % 3 === 2 && "lead-3", posts.length % 2 === 1 && "lead-2"].filter(Boolean);
  return (
    <>
      <JsonLd
        data={{
          "@context": "https://schema.org",
          "@type": "Blog",
          name: "Qubit blog",
          url: `${ORIGIN}/blog`,
          publisher: PUBLISHER,
          blogPost: posts.map((p) => ({ "@type": "BlogPosting", headline: p.data.headline, url: `${ORIGIN}/blog/${p.id}`, datePublished: p.data.date })),
        }}
      />
      <Base>
        <main>
          <section className="tile blog-head" aria-labelledby="blog-title">
            <h1 id="blog-title">Blog</h1>
            <p className="lede">
              How Qubit compares with Lens, Freelens, OpenLens, Aptakube, k9s, Headlamp, Termius, Tabby, PuTTY, MobaXterm, WinSCP, Royal TSX, Warp, Teleport and Infisical, how to do everyday kubectl and SSH tasks, and what&apos;s new in Qubit. Qubit is a native app for SSH
              hosts, terminals and Kubernetes on Mac, Windows and Linux, with an end-to-end encrypted vault you can share with your team.
            </p>
          </section>
          <section className={["post-grid post-grid-index", ...lead].join(" ")} aria-label="Posts">
            {posts.map((post, i) => (
              <PostCard post={post} level="h2" eager={i <= 2} key={post.id} />
            ))}
          </section>
          <TryQubit />
        </main>
      </Base>
    </>
  );
}
