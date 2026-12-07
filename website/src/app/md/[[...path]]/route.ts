import { getDocMarkdown } from "@/lib/docs/markdown";
import { getLandingPage, getPost } from "@/lib/site/content";
import { llmsTxt, markdownResponse } from "@/lib/site/llms";
import { section } from "@/lib/site/markdown";

// Markdown copies of pages, for agents that send Accept: text/markdown. src/proxy.ts rewrites those
// requests here; a direct visit to /md is a 404.
async function markdownOf(path: string[]): Promise<string | null> {
  if (path[0] === "docs") return getDocMarkdown(path.slice(1));
  // The home page: the site's index for agents, as llms.txt.
  if (path.length === 0) return llmsTxt();
  if (path.length === 1) {
    const page = await getLandingPage(path[0]);
    if (!page) return null;
    const { headline, description, faq } = page.data;
    return `${section({ title: headline, path: `/${page.id}`, description, body: page.body, faq })}\n`;
  }
  if (path.length === 2 && path[0] === "blog") {
    const post = await getPost(path[1]);
    if (!post) return null;
    const { headline, description } = post.data;
    return `${section({ title: headline, path: `/blog/${post.id}`, description, body: post.body })}\n`;
  }
  return null;
}

export async function GET(_request: Request, { params }: { params: Promise<{ path?: string[] }> }) {
  const { path = [] } = await params;
  const markdown = await markdownOf(path);
  if (markdown === null) return new Response("Not found\n", { status: 404 });
  return markdownResponse(markdown);
}
