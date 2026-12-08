// A post's or landing page's MDX body, compiled on the server with the components it may use:
// <Shot>, <Yes /> and <No />. Compiled once per file while the server runs.
import { compileMDX } from "next-mdx-remote/rsc";
import type { ReactElement } from "react";
import rehypeSlug from "rehype-slug";
import remarkGfm from "remark-gfm";
import { rehypeNoEmail } from "@/lib/site/rehype-no-email";
import Icon from "./Icon";
import Picture from "./Picture";

/** A blog screenshot on one of the gradients, with its caption:
 * <Shot name="ssh-hosts" g="mint" alt="…">Caption</Shot> in a post. */
function Shot({ name, g, alt, children }: { name: string; g: string; alt: string; children?: React.ReactNode }) {
  return (
    <figure className="render">
      <div className={`render-stage pearl g-${g}`}>
        <Picture name={`blog-${name}`} alt={alt} className="shot" />
      </div>
      {children ? <figcaption>{children}</figcaption> : null}
    </figure>
  );
}

const Yes = () => <Icon name="check" className="yes" label="Yes" />;

const No = () => (
  <span className="no" role="img" aria-label="No">
    –
  </span>
);

// The MDX is written with HTML's `class`; React wants `className`.
type Node = { type?: string; attributes?: { type: string; name?: string }[]; children?: Node[] };
function remarkClassName() {
  const walk = (node: Node) => {
    if (node.type === "mdxJsxFlowElement" || node.type === "mdxJsxTextElement") {
      for (const attr of node.attributes ?? []) {
        if (attr.type === "mdxJsxAttribute" && attr.name === "class") attr.name = "className";
      }
    }
    node.children?.forEach(walk);
  };
  return (tree: Node) => walk(tree);
}

async function compile(source: string) {
  const { content } = await compileMDX({
    source,
    components: { Shot, Yes, No },
    options: { mdxOptions: { remarkPlugins: [remarkGfm, remarkClassName], rehypePlugins: [rehypeSlug, rehypeNoEmail] } },
  });
  return content;
}

const cache = new Map<string, Promise<ReactElement>>();

export default async function Mdx({ id, source }: { id: string; source: string }) {
  if (process.env.NODE_ENV === "development") return compile(source);
  let content = cache.get(id);
  if (!content) {
    content = compile(source);
    content.catch(() => cache.delete(id));
    cache.set(id, content);
  }
  return content;
}
