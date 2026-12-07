import { openSync, readSync, closeSync } from "node:fs";
import path from "node:path";
import type { Element, Root as HastRoot } from "hast";
import { toString } from "hast-util-to-string";
import type { Root as MdastRoot, RootContent } from "mdast";
import type { MdxJsxAttribute, MdxJsxFlowElement } from "mdast-util-mdx-jsx";
import { visit } from "unist-util-visit";

// Compile-time rewrites of the MDX tree, so the components stay simple and render on the server.

type Parent = { children: RootContent[] };

function attr(node: MdxJsxFlowElement, name: string): string | undefined {
  const a = node.attributes.find((x): x is MdxJsxAttribute => x.type === "mdxJsxAttribute" && x.name === name);
  return typeof a?.value === "string" ? a.value : undefined;
}

function setAttr(node: MdxJsxFlowElement, name: string, value: string) {
  node.attributes = node.attributes.filter((x) => !(x.type === "mdxJsxAttribute" && x.name === name));
  node.attributes.push({ type: "mdxJsxAttribute", name, value });
}

function jsx(name: string, attributes: Record<string, string>, children: MdxJsxFlowElement["children"]): MdxJsxFlowElement {
  return {
    type: "mdxJsxFlowElement",
    name,
    attributes: Object.entries(attributes).map(([n, value]) => ({ type: "mdxJsxAttribute", name: n, value })),
    children,
  };
}

function isJsx(node: RootContent, name?: string): node is MdxJsxFlowElement {
  return node.type === "mdxJsxFlowElement" && (name === undefined || node.name === name);
}

/** The width and height of a .webp in public/, or null. */
function webpSize(src: string): { width: number; height: number } | null {
  if (!src.startsWith("/") || !src.endsWith(".webp")) return null;
  const file = path.join(process.cwd(), "public", path.normalize(src));
  const b = Buffer.alloc(30);
  let fd: number | undefined;
  try {
    fd = openSync(file, "r");
    readSync(fd, b, 0, 30, 0);
  } catch {
    return null;
  } finally {
    if (fd !== undefined) closeSync(fd);
  }
  if (b.toString("ascii", 0, 4) !== "RIFF" || b.toString("ascii", 8, 12) !== "WEBP") return null;
  const chunk = b.toString("ascii", 12, 16);
  if (chunk === "VP8X") return { width: 1 + b.readUIntLE(24, 3), height: 1 + b.readUIntLE(27, 3) };
  if (chunk === "VP8 ") return { width: b.readUInt16LE(26) & 0x3fff, height: b.readUInt16LE(28) & 0x3fff };
  if (chunk === "VP8L") {
    const bits = b.readUInt32LE(21);
    return { width: (bits & 0x3fff) + 1, height: ((bits >> 14) & 0x3fff) + 1 };
  }
  return null;
}

/**
 * Remark plugin:
 * - `<CodeGroup>` of fenced blocks becomes `<Tabs variant="code">`, one `<Tab>` per block, named by
 *   the fence's title (```bash Docker).
 * - Every `<Tabs>` gets a `titles` attribute (JSON), so its client half needn't look at children.
 * - Screenshots come as a light-only `<img>` and a dark-only twin; the pair becomes one `<Shot>`
 *   (a <picture> that downloads only the one the theme shows), sized from the file so nothing
 *   jumps as it loads.
 */
export function remarkDocs() {
  return (tree: MdastRoot) => {
    visit(tree, "mdxJsxFlowElement", (node: MdxJsxFlowElement) => {
      if (node.name === "CodeGroup") {
        node.name = "Tabs";
        setAttr(node, "variant", "code");
        node.children = node.children
          .filter((c) => c.type === "code")
          .map((c) => {
            const title = (c.type === "code" && (c.meta?.trim() || c.lang)) || "Code";
            if (c.type === "code") c.meta = null;
            return jsx("Tab", { title }, [c]);
          });
      }
      if (node.name === "Tabs") {
        const titles = node.children.filter((c): c is MdxJsxFlowElement => isJsx(c as RootContent, "Tab")).map((t) => attr(t, "title") ?? "");
        setAttr(node, "titles", JSON.stringify(titles));
      }
    });

    const pair = (parent: Parent) => {
      const out: RootContent[] = [];
      const kids = parent.children;
      for (let i = 0; i < kids.length; i++) {
        const a = kids[i];
        const b = kids[i + 1];
        if (isJsx(a, "img") && b && isJsx(b, "img")) {
          const ca = (attr(a, "className") ?? "").split(/\s+/);
          const cb = (attr(b, "className") ?? "").split(/\s+/);
          if (ca.includes("light-only") && cb.includes("dark-only")) {
            const light = attr(a, "src") ?? "";
            const size = webpSize(light);
            out.push(
              jsx(
                "Shot",
                {
                  light,
                  dark: attr(b, "src") ?? "",
                  alt: attr(a, "alt") ?? "",
                  className: ca.filter((c) => c && c !== "light-only").join(" "),
                  ...(size ? { width: String(size.width), height: String(size.height) } : {}),
                },
                [],
              ),
            );
            i++;
            continue;
          }
        }
        out.push(a);
      }
      parent.children = out;
    };
    pair(tree as unknown as Parent);
    visit(tree, (node) => {
      if ("children" in node && node !== tree) pair(node as unknown as Parent);
    });
  };
}

export type TocItem = { id: string; text: string; depth: 2 | 3 };

/** Rehype plugin (after rehype-slug): collects the h2 and h3 headings into `toc`. */
export function rehypeToc(toc: TocItem[]) {
  return () => (tree: HastRoot) => {
    visit(tree, "element", (node: Element) => {
      if ((node.tagName === "h2" || node.tagName === "h3") && typeof node.properties.id === "string") {
        toc.push({ id: node.properties.id, text: toString(node), depth: node.tagName === "h2" ? 2 : 3 });
      }
    });
  };
}
