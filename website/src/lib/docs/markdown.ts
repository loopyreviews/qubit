// The Markdown source of a docs page, for agents (Accept: text/markdown) and llms-full.txt.
export async function getDocMarkdown(_slug: string[]): Promise<string | null> {
  return null;
}

export type DocPage = { slug: string[]; title: string; description?: string };

// Every docs page in navigation order, for the sitemap and llms.txt.
export async function listDocPages(): Promise<DocPage[]> {
  return [];
}
