import type { ReactElement } from "react";
import { compileMDX } from "next-mdx-remote/rsc";
import rehypeSlug from "rehype-slug";
import remarkGfm from "remark-gfm";
import { mdxComponents } from "@/components/docs/mdx";
import { readSource, type Frontmatter } from "./content";
import { rehypeNoEmail } from "@/lib/site/rehype-no-email";
import { rehypeCode } from "./highlight";
import { remarkDocs, rehypeToc, type TocItem } from "./plugins";

export type CompiledDoc = { content: ReactElement; frontmatter: Frontmatter; toc: TocItem[] };

const cache = new Map<string, Promise<CompiledDoc | null>>();
const dev = process.env.NODE_ENV !== "production";

async function compile(id: string): Promise<CompiledDoc | null> {
  const source = await readSource(id);
  if (source === null) return null;
  const toc: TocItem[] = [];
  const { content, frontmatter } = await compileMDX<Frontmatter>({
    source,
    components: mdxComponents,
    options: {
      parseFrontmatter: true,
      // The content is ours, and `<Columns cols={2}>` is an expression.
      blockJS: false,
      mdxOptions: {
        // Table alignment stays an `align` attribute; the default turns it into a style
        // attribute, which the CSP blocks.
        tableCellAlignToStyle: false,
        remarkPlugins: [remarkGfm, remarkDocs],
        rehypePlugins: [rehypeSlug, rehypeToc(toc), rehypeCode, rehypeNoEmail],
      },
    },
  });
  return { content, frontmatter, toc };
}

/**
 * A page, compiled once per process and kept in memory: pages render per request (for the CSP
 * nonce), but the MDX only changes with a deploy. In development it recompiles every time so
 * edits show up.
 */
export function getCompiledDoc(id: string): Promise<CompiledDoc | null> {
  if (dev) return compile(id);
  let entry = cache.get(id);
  if (!entry) {
    entry = compile(id).catch((error) => {
      cache.delete(id);
      throw error;
    });
    cache.set(id, entry);
  }
  return entry;
}
