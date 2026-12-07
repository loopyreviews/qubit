import { listDocPages } from "@/lib/docs/markdown";
import { ORIGIN } from "@/lib/site/config";
import { getLanding, getPosts, latest } from "@/lib/site/content";
import { docPath } from "@/lib/site/llms";

export async function GET() {
  const [pages, posts, docs] = await Promise.all([getLanding(), getPosts(), listDocPages()]);
  const newest = latest(posts);
  const urls: [string, string | null][] = [
    ["/", newest],
    ["/blog", newest],
    ...pages.map((p): [string, string] => [`/${p.id}`, p.data.updated ?? p.data.date]),
    ["/download", newest],
    ...posts.map((p): [string, string] => [`/blog/${p.id}`, p.data.updated ?? p.data.date]),
    // Docs pages carry no date of their own.
    ...docs.map((d): [string, null] => [docPath(d.slug), null]),
  ];
  const body = urls.map(([u, d]) => `  <url><loc>${ORIGIN}${u}</loc>${d ? `<lastmod>${d}</lastmod>` : ""}</url>`).join("\n");
  return new Response(`<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${body}\n</urlset>\n`, {
    headers: { "Content-Type": "application/xml" },
  });
}
