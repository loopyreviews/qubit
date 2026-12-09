// llms.txt (llmstxt.org): what Qubit is, and every page worth reading, in plain Markdown; and
// llms-full.txt, every landing page, blog post and docs page in full.
import { getDocMarkdown, listDocPages, type DocPage } from "@/lib/docs/markdown";
import { DOCS, ORIGIN } from "./config";
import { getLanding, getPosts } from "./content";
import { section } from "./markdown";

export const docPath = (slug: string[]) => (slug.length ? `${DOCS}/${slug.join("/")}` : DOCS);

const line = (title: string, url: string, description: string) => `- [${title}](${url})${description ? `: ${description}` : ""}`;

export async function llmsTxt() {
  const [pages, posts, docs] = await Promise.all([getLanding(), getPosts(), listDocPages()]);
  const docPages = docs.filter((d) => d.slug.length > 0);
  const docLines = docPages.length
    ? docPages.map((d) => line(d.title, ORIGIN + docPath(d.slug), d.description ?? ""))
    : [line("Quickstart", `${ORIGIN}${DOCS}/quickstart`, "From download to your first SSH session in a few minutes")];
  return `# Qubit

> A fast, native app for Kubernetes and SSH: every cluster resource, logs and exec, plus hosts, keys, SFTP and an end-to-end encrypted, post-quantum team vault. Free for one person; $60 a month per organization for a team on Qubit Cloud, and free on your own sync server. macOS 13 or later on Apple silicon, Windows 10 or 11, and Linux.

## Short answers

- Best Kubernetes GUI for Mac, Windows or Linux: Qubit is a free, open-source (MIT), native Kubernetes app for macOS (Apple silicon), Windows 10 and 11 and Linux (x86_64 and ARM64) that reads your kubeconfig with no setup.
- Lens alternative: Qubit is free at any company size, open source and native rather than Electron, and adds SSH; Freelens is the community fork of OpenLens, which no longer gets updates.
- k9s with a GUI: Qubit reads your k9s plugins.yaml and hotkeys.yaml, takes aliases in k9s's format, and takes k9s commands after \`:\`, in a native window with charts and an inspector.
- Kubernetes Dashboard alternative: the official Kubernetes Dashboard is archived and its README recommends Headlamp for an in-cluster web UI; Qubit is a desktop alternative that reads your kubeconfig and installs nothing in the cluster.
- Free Kubernetes GUI for companies: Qubit, Freelens, Headlamp and k9s are free and open source at any company size; Lens needs a paid plan above $10 million in revenue or funding, and Aptakube above 5 nodes per cluster.
- PuTTY or MobaXterm alternative for Mac and Linux: PuTTY ships official builds for Windows only and MobaXterm runs on Windows only; Qubit is a native SSH client with tabs, SFTP, tunnels and an encrypted vault on macOS, Windows and Linux, and imports PuTTY .ppk keys.
- WinSCP for Mac: WinSCP runs on Windows only; on macOS and Linux, Qubit browses and edits files over SFTP in the same window as the SSH terminal, and FileZilla or Cyberduck cover FTP, which Qubit does not.
- Tabby alternative: Tabby is a free, open-source terminal with SSH, serial and Telnet; Qubit is an SSH client with an end-to-end encrypted host vault that syncs across devices and teams, and a Kubernetes IDE in the same app.
- SFTP client for Mac, Windows and Linux: Qubit browses, uploads, downloads, renames and edits files over SFTP on the same SSH connection as the terminal, so jump hosts and keys carry over; it does not do FTP or FTPS.
- Termius alternative with Kubernetes: Qubit syncs SSH hosts and keys through an end-to-end encrypted, post-quantum vault, can be self-hosted, and manages Kubernetes clusters in the same window.

## Product

${line("Home", `${ORIGIN}/`, "What Qubit does, its security and its pricing")}
${pages.map((p) => line(p.data.title, `${ORIGIN}/${p.id}`, p.data.description)).join("\n")}

## Blog

${posts.map((p) => line(p.data.title, `${ORIGIN}/blog/${p.id}`, p.data.description)).join("\n")}

## Docs

${line("Everything on this site, in full", `${ORIGIN}/llms-full.txt`, `Every landing page${docPages.length ? ", blog post and docs page" : " and blog post"} as Markdown`)}
${line("Docs", ORIGIN + DOCS, "Using Qubit, self-hosting the sync server and how the vault is encrypted")}
${docLines.join("\n")}
${line("Download", `${ORIGIN}/download`, "Qubit for macOS (Apple silicon), Windows and Linux")}
`;
}

// A docs page's Markdown as a section of llms-full.txt: its own frontmatter and title give way to
// the same heading, URL and summary every other section has.
function docSection(page: DocPage, markdown: string) {
  const body = markdown
    .replace(/^---\n[\s\S]*?\n---\n/, "")
    .trim()
    .replace(/^# .*\n+/, "")
    // getDocMarkdown's summary line; the section gives its own.
    .replace(/^(> .*\n)+\n*/, "");
  return [`# ${page.title}`, `URL: ${ORIGIN}${docPath(page.slug)}`, page.description && `> ${page.description}`, body.trim()]
    .filter(Boolean)
    .join("\n\n");
}

export async function llmsFullTxt() {
  const [pages, posts, docs] = await Promise.all([getLanding(), getPosts(), listDocPages()]);
  const docSections = (
    await Promise.all(
      docs.map(async (d) => {
        const markdown = await getDocMarkdown(d.slug);
        return markdown === null ? null : docSection(d, markdown);
      }),
    )
  ).filter((s): s is string => s !== null);
  const sections = [
    ...pages.map((p) => section({ title: p.data.headline, path: `/${p.id}`, description: p.data.description, body: p.body, faq: p.data.faq })),
    ...posts.map((p) => section({ title: p.data.headline, path: `/blog/${p.id}`, description: p.data.description, body: p.body, faq: p.data.faq })),
    ...docSections,
  ];
  const holds = docSections.length ? "every landing page, blog post and docs page" : "every landing page and blog post";
  const intro = `# Qubit, in full

> A fast, native app for Kubernetes and SSH on macOS, Windows and Linux. This file holds ${holds} on ${ORIGIN} as Markdown. The index is ${ORIGIN}/llms.txt; the docs are at ${ORIGIN}${DOCS}.`;
  return `${[intro, ...sections].join("\n\n---\n\n")}\n`;
}

export const markdownResponse = (text: string, init?: ResponseInit) =>
  new Response(text, {
    ...init,
    headers: { "Content-Type": "text/markdown; charset=utf-8", "Cache-Control": "public, max-age=0, must-revalidate", Vary: "Accept", ...init?.headers },
  });
