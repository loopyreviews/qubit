// llms.txt (llmstxt.org): what Qubit is, and every page worth reading, in plain Markdown.
import { getLanding, getPosts } from "./posts";
import { DOCS, ORIGIN } from "./site";

export async function llmsTxt() {
  const [pages, posts] = await Promise.all([getLanding(), getPosts()]);
  const line = (title: string, path: string, description: string) => `- [${title}](${ORIGIN}${path}): ${description}`;
  return `# Qubit

> A fast, native app for Kubernetes and SSH: every cluster resource, logs and exec, plus hosts, keys, SFTP and an end-to-end encrypted, post-quantum team vault. Free for one person; $60 a month per organization for a team on Qubit Cloud, and free on your own sync server. macOS 13 or later on Apple silicon, Windows 10 or 11, and Linux.

## Product

${line("Home", "/", "What Qubit does, its security and its pricing")}
${pages.map((p) => line(p.data.title, `/${p.id}`, p.data.description)).join("\n")}

## Compare

${posts.map((p) => line(p.data.title, `/blog/${p.id}`, p.data.description)).join("\n")}

## Docs

- [Everything on this site, in full](${ORIGIN}/llms-full.txt): Every landing page and comparison as Markdown
- [Docs](${DOCS}): Using Qubit, self-hosting the sync server and how the vault is encrypted
- [Quickstart](${DOCS}/quickstart): From download to your first SSH session in a few minutes
- [Download](${ORIGIN}/download): Qubit for macOS (Apple silicon), Windows and Linux
`;
}

export const markdownResponse = (text: string) => new Response(text, { headers: { "Content-Type": "text/markdown; charset=utf-8" } });
