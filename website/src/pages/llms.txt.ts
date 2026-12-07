import { llmsTxt } from "../lib/llms";

export const GET = async () => new Response(await llmsTxt());
