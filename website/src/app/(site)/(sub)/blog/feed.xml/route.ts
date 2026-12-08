import { ORIGIN } from "@/lib/site/config";
import { getPosts } from "@/lib/site/content";

const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);

export async function GET() {
  const items = (await getPosts())
    .map(
      (p) => `  <item>
    <title>${esc(p.data.headline)}</title>
    <link>${ORIGIN}/blog/${p.id}</link>
    <guid>${ORIGIN}/blog/${p.id}</guid>
    <pubDate>${new Date(`${p.data.date}T12:00:00Z`).toUTCString()}</pubDate>
    <description>${esc(p.data.description)}</description>
  </item>`,
    )
    .join("\n");
  return new Response(
    `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:atom="http://www.w3.org/2005/Atom">
<channel>
  <title>Qubit blog</title>
  <link>${ORIGIN}/blog</link>
  <atom:link href="${ORIGIN}/blog/feed.xml" rel="self" type="application/rss+xml"/>
  <description>How Qubit compares, kubectl how-tos, and what's new.</description>
  <language>en</language>
${items}
</channel>
</rss>
`,
    { headers: { "Content-Type": "application/rss+xml" } },
  );
}
