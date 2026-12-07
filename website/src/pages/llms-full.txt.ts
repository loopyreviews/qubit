// llms-full.txt: every landing page and post in full, as plain Markdown, so an AI assistant can
// read everything the site says in one request.
import { section } from "../lib/markdown";
import { getLanding, getPosts } from "../lib/posts";
import { ORIGIN } from "../lib/site";

export async function GET() {
  const [pages, posts] = await Promise.all([getLanding(), getPosts()]);
  const sections = [
    ...pages.map((p) => section({ title: p.data.headline, path: `/${p.id}`, description: p.data.description, body: p.body ?? "", faq: p.data.faq })),
    ...posts.map((p) => section({ title: p.data.headline, path: `/blog/${p.id}`, description: p.data.description, body: p.body ?? "" })),
  ];
  const intro = `# Qubit, in full

> A fast, native app for Kubernetes and SSH on macOS, Windows and Linux. This file holds every landing page and comparison on ${ORIGIN} as Markdown. The index is ${ORIGIN}/llms.txt; the docs are at https://docs.usequbit.app.`;
  return new Response(`${[intro, ...sections].join("\n\n---\n\n")}\n`);
}
