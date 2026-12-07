// The home page's Markdown, for a request to / that asks for text/markdown (server/worker.js).
import { llmsTxt, markdownResponse } from "../lib/llms";

export const GET = async () => markdownResponse(await llmsTxt());
