// Cloudflare's Email Address Obfuscation rewrites anything in the HTML that looks like an email
// address into a "[email protected]" link that only JavaScript decodes. In our how-tos that hit
// every `ssh deploy@bastion.example.com`, so crawlers, AI assistants and readers without JS saw
// broken commands. Putting the `@` of such text in its own <span> keeps what people see and copy the
// same while leaving no address in the raw HTML for Cloudflare to match.
import type { Element, Root, Text } from "hast";
import { visit, SKIP } from "unist-util-visit";

const ADDRESS_AT = /(?<=[\w.%+-])@(?=[\w-]+\.[A-Za-z])/;

export function rehypeNoEmail() {
  return (tree: Root) => {
    visit(tree, "text", (node: Text, index, parent) => {
      if (!parent || index === undefined || !ADDRESS_AT.test(node.value)) return;
      const parts = node.value.split(ADDRESS_AT);
      const out: (Text | Element)[] = [];
      parts.forEach((value, i) => {
        if (i > 0) out.push({ type: "element", tagName: "span", properties: {}, children: [{ type: "text", value: "@" }] });
        if (value) out.push({ type: "text", value });
      });
      parent.children.splice(index, 1, ...(out as typeof parent.children));
      return [SKIP, index + out.length];
    });
  };
}
