import { getLanding, getPosts, latest } from "../lib/posts";
import { ORIGIN } from "../lib/site";

export async function GET() {
  const [pages, posts] = await Promise.all([getLanding(), getPosts()]);
  const newest = latest(posts);
  const urls: [string, string][] = [
    ["/", newest],
    ["/blog", newest],
    ...pages.map((p): [string, string] => [`/${p.id}`, p.data.updated ?? p.data.date]),
    ["/download", newest],
    ...posts.map((p): [string, string] => [`/blog/${p.id}`, p.data.updated ?? p.data.date]),
  ];
  const body = urls.map(([u, d]) => `  <url><loc>${ORIGIN}${u}</loc><lastmod>${d}</lastmod></url>`).join("\n");
  return new Response(`<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${body}\n</urlset>\n`, {
    headers: { "Content-Type": "application/xml" },
  });
}
