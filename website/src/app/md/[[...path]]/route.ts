import { getDocMarkdown } from "@/lib/docs/markdown";

// Markdown copies of pages, for agents that send Accept: text/markdown. src/proxy.ts rewrites those
// requests here; a direct visit to /md is a 404.
export async function GET(_request: Request, { params }: { params: Promise<{ path?: string[] }> }) {
  const { path = [] } = await params;
  const markdown = path[0] === "docs" ? await getDocMarkdown(path.slice(1)) : null;
  if (markdown === null) return new Response("Not found\n", { status: 404 });
  return new Response(markdown, {
    headers: {
      "Content-Type": "text/markdown; charset=utf-8",
      "Cache-Control": "public, max-age=0, must-revalidate",
      Vary: "Accept",
    },
  });
}
