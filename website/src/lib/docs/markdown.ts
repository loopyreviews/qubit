import matter from "gray-matter";
import type { BlockContent, Image, List, ListItem, Nodes, Paragraph, PhrasingContent, Root, RootContent } from "mdast";
import type { MdxJsxAttribute, MdxJsxFlowElement, MdxJsxTextElement } from "mdast-util-mdx-jsx";
import remarkFrontmatter from "remark-frontmatter";
import remarkGfm from "remark-gfm";
import remarkMdx from "remark-mdx";
import remarkParse from "remark-parse";
import remarkStringify from "remark-stringify";
import { unified } from "unified";
import { SITE } from "@/lib/site";
import { type Frontmatter, getPages, idFor, readSource } from "./content";

// Plain Markdown copies of the docs, for agents (Accept: text/markdown, see src/proxy.ts) and
// llms-full.txt. The MDX components are flattened into Markdown a reader without them follows:
// steps become a numbered list, fields and cards bullet lists, callouts quotes, tabs and
// accordions bold labels over their content. Links and images become absolute URLs.

type Jsx = MdxJsxFlowElement | MdxJsxTextElement;

const parser = unified().use(remarkParse).use(remarkMdx).use(remarkGfm).use(remarkFrontmatter);
// A separate processor without remark-mdx, so the output doesn't escape braces and angle brackets
// the way MDX needs.
const printer = unified().use(remarkGfm, { tablePipeAlign: false }).use(remarkStringify, {
  bullet: "-",
  emphasis: "_",
  rule: "-",
  fences: true,
  listItemIndent: "one",
});

function attr(node: Jsx, name: string): string | true | undefined {
  const a = node.attributes.find((x): x is MdxJsxAttribute => x.type === "mdxJsxAttribute" && x.name === name);
  if (!a) return undefined;
  if (a.value === null || a.value === undefined) return true;
  return typeof a.value === "string" ? a.value : a.value.value;
}

const str = (node: Jsx, name: string) => {
  const v = attr(node, name);
  return typeof v === "string" ? v : undefined;
};

const absolute = (url: string) => (url.startsWith("/") && !url.startsWith("//") ? `${SITE}${url}` : url);
const text = (value: string): PhrasingContent => ({ type: "text", value });
const strong = (value: string): PhrasingContent => ({ type: "strong", children: [text(value)] });
const para = (children: PhrasingContent[]): Paragraph => ({ type: "paragraph", children });

function isJsx(node: Nodes, name?: string): node is Jsx {
  return (node.type === "mdxJsxFlowElement" || node.type === "mdxJsxTextElement") && (name === undefined || node.name === name);
}

function classes(node: Jsx): string[] {
  return (str(node, "className") ?? "").split(/\s+/);
}

function image(node: Jsx): Image {
  return { type: "image", url: absolute(str(node, "src") ?? ""), alt: str(node, "alt") ?? "" };
}

/** A block's children with a label in front: "**Label** first paragraph…" or a label paragraph. */
function labelled(label: PhrasingContent[], children: RootContent[]): RootContent[] {
  const [first, ...rest] = children;
  if (first?.type === "paragraph") return [para([...label, text(" "), ...first.children]), ...rest];
  return [para(label), ...children];
}

function item(children: RootContent[]): ListItem {
  return { type: "listItem", spread: children.length > 1, children: children as BlockContent[] };
}

function list(ordered: boolean, items: ListItem[]): List {
  return { type: "list", ordered, start: ordered ? 1 : undefined, spread: items.some((i) => i.spread), children: items };
}

function param(node: Jsx): ListItem {
  const name = str(node, "path") ?? str(node, "query") ?? str(node, "body") ?? "";
  const facts: PhrasingContent[] = [];
  const type = str(node, "type");
  if (type) facts.push(text(type));
  if (attr(node, "required")) facts.push(text("required"));
  const fallback = str(node, "default");
  if (fallback !== undefined) facts.push(text("default "), { type: "inlineCode", value: fallback });
  const head: PhrasingContent[] = [{ type: "inlineCode", value: name }];
  if (facts.length) {
    head.push(text(" ("));
    facts.forEach((f, i) => {
      // "default" and its value are one fact.
      if (i > 0 && !(f.type === "inlineCode")) head.push(text(", "));
      head.push(f);
    });
    head.push(text(")"));
  }
  const body = convert((node.children ?? []) as RootContent[]);
  return item([para(head), ...body]);
}

function card(node: Jsx): ListItem {
  const title = str(node, "title") ?? "";
  const href = str(node, "href");
  const label: PhrasingContent = href ? { type: "link", url: absolute(href), children: [text(title)] } : strong(title);
  const body = convert((node.children ?? []) as RootContent[]);
  const [first, ...rest] = body;
  if (first?.type === "paragraph") return item([para([label, text(": "), ...first.children]), ...rest]);
  return item([para([label]), ...body]);
}

const CALLOUTS: Record<string, string> = { Note: "Note", Info: "Note", Tip: "Tip", Warning: "Warning" };

function convert(nodes: RootContent[]): RootContent[] {
  const out: RootContent[] = [];
  for (let i = 0; i < nodes.length; i++) {
    const node = nodes[i];

    if (node.type === "yaml" || node.type === "mdxjsEsm" || node.type === "mdxFlowExpression" || node.type === "mdxTextExpression") continue;

    if (isJsx(node)) {
      const name = node.name ?? "";
      const kids = (node.children ?? []) as RootContent[];

      // Runs of fields and of cards become one list.
      if (name === "ParamField" || name === "Card") {
        const items: ListItem[] = [];
        while (i < nodes.length && isJsx(nodes[i], name)) {
          items.push(name === "Card" ? card(nodes[i] as Jsx) : param(nodes[i] as Jsx));
          i++;
        }
        i--;
        out.push(list(false, items));
        continue;
      }
      if (name === "Steps") {
        const steps = kids.filter((k) => isJsx(k, "Step")) as Jsx[];
        out.push(list(true, steps.map((s) => item([para([strong(str(s, "title") ?? "")]), ...convert((s.children ?? []) as RootContent[])]))));
        continue;
      }
      if (name === "Accordion" || name === "Tab") {
        out.push(para([strong(str(node, "title") ?? "")]), ...convert(kids));
        continue;
      }
      if (CALLOUTS[name]) {
        out.push({ type: "blockquote", children: labelled([strong(`${CALLOUTS[name]}:`)], convert(kids)) as BlockContent[] });
        continue;
      }
      if (name === "img") {
        if (classes(node).includes("dark-only")) continue;
        const img = image(node);
        out.push((node.type === "mdxJsxFlowElement" ? para([img]) : img) as RootContent);
        continue;
      }
      // Everything else (Columns, AccordionGroup, Tabs, CodeGroup, span, kbd…) gives way to its
      // content.
      out.push(...convert(kids));
      continue;
    }

    if (node.type === "link") node.url = absolute(node.url);
    if (node.type === "image") node.url = absolute(node.url);
    if ("children" in node) {
      (node as { children: RootContent[] }).children = convert((node as { children: RootContent[] }).children);
    }
    out.push(node);
  }
  // An inline dark-only <img> leaves a paragraph that is only whitespace.
  return out.filter((n) => !(n.type === "paragraph" && n.children.every((c) => c.type === "text" && !c.value.trim())));
}

const cache = new Map<string, string>();

// The Markdown source of a docs page, for agents (Accept: text/markdown) and llms-full.txt.
export async function getDocMarkdown(slug: string[]): Promise<string | null> {
  const id = idFor(slug);
  if (id === null) return null;
  const hit = cache.get(id);
  if (hit !== undefined && process.env.NODE_ENV === "production") return hit;
  const source = await readSource(id);
  if (source === null) return null;
  const fm = matter(source).data as Frontmatter;
  const tree = parser.parse(source) as Root;
  tree.children = convert(tree.children);
  const body = printer.stringify(tree).trim();
  const head = [`# ${fm.title}`, fm.description ? `> ${fm.description}` : ""].filter(Boolean).join("\n\n");
  const markdown = `${head}\n\n${body}\n`;
  cache.set(id, markdown);
  return markdown;
}

export type DocPage = { slug: string[]; title: string; description?: string };

// Every docs page in navigation order, for the sitemap and llms.txt.
export async function listDocPages(): Promise<DocPage[]> {
  return (await getPages()).map((p) => ({ slug: p.slug, title: p.title, ...(p.description ? { description: p.description } : {}) }));
}
