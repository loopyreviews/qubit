// llms-full.txt: every landing page, post and docs page in full, as plain Markdown, so an AI
// assistant can read everything the site says in one request.
import { llmsFullTxt } from "@/lib/site/llms";

export async function GET() {
  return new Response(await llmsFullTxt(), { headers: { "Content-Type": "text/plain; charset=utf-8" } });
}
